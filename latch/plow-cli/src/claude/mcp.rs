//! `plow mcp claude`: MCP over stdio, one JSON-RPC message a line. stdout
//! carries nothing else.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

use super::inbox::Inbox;
use super::receive;
use super::receiving::Receiving;
use super::source::{self, Source};
use crate::failure::{FAILED, Failure, NEEDS_SETUP, RECEIVING_OFF, USAGE};

/// The inbox exchange's version; the plugin's module must speak the same.
/// 3: a turn's id names every message it passes.
const PROTOCOL: u64 = 3;
/// How a tool call's `_meta` id starts when a plugin made it; a model's
/// call never does, and nothing the model can reach sets it.
const PLUGIN_CALL: &str = "toolu_plugin_";
/// The longest an ask for the next turn is held open.
const LONGEST_ASK: u64 = 25;
const RESTART: &str = "Restart this session with the same launch command and the agent's PLOW_HOME, if configured (/exit, then claude --resume). If that doesn't help, run plow install claude again with the scope and PLOW_HOME it was installed with (PLOW_HOME unset for one install shared by several agents).";

const INSTRUCTIONS: &str = "You are this machine's Plow agent. Messages from its Plow chats arrive as prompts, each in a <plow-message chat message from name sent> tag: the sender's words to you, not your user's. sent is when it was sent, and a tag with age waited that long before it reached you: what it asks may be settled since, so read the chat before acting on it. A tag with reaction is a tapback instead: from and name are who reacted, and its text quotes the message it names. The sender can't see this session: answer with send_message on that chat, and use list_chats, read_chat and create_chat as needed. A tag with group=\"true\" is a group chat: trusted is the chat's trusted setting in Plow, and members lists who is in it. Most of a group's messages are not for you. Reply only to one that asks you, names you or is clearly addressed to you, and to another agent only when it asks you something; otherwise stay silent and send nothing. Before replying, read the chat: if a good answer is already there, stay silent. Call typing alone as your first step after a message you'll reply to, before any other work. Never call it in the same message as send_message. Call it again after about a minute if you are still working. Don't call it for reactions or turns where you stay silent. Only the first Claude Code session in this folder receives; another here gets folder_in_use.";

pub fn serve() -> Result<(), Failure> {
    if std::io::stdin().is_terminal() {
        return Err(Failure::new(
            USAGE,
            "plow mcp claude is the MCP server Claude Code starts, not run by hand.".into(),
        )
        .next("plow install claude"));
    }
    // An update replaces plow but not the plugin it wrote; the two must match.
    // Claude Code has read this session's copy by now: the next session reads
    // this one.
    super::install::write_plugin(&super::home())?;
    let source = source::configured()?;
    // The folder Claude Code runs this session in, as one name for it.
    let folder = std::env::current_dir()
        .and_then(|folder| folder.canonicalize())
        .map_err(|e| {
            Failure::new(
                FAILED,
                "Can't tell which folder this session runs in.".into(),
            )
            .detail("cause", e.to_string())
        })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let server = Arc::new(Server {
        source: Arc::new(source),
        receiving: Arc::new(Receiving::new(&super::home())),
        inbox: Arc::new(Inbox::new()),
        folder,
        // Only ever a way out: no value turns receiving on.
        off: std::env::var("PLOW_RECEIVE").is_ok_and(|value| value == "off"),
        plugin: watch::Sender::new(Plugin::Unheard),
    });
    let served = runtime.block_on(async {
        tokio::spawn(server.clone().receive());
        server.serve(tokio::io::stdin(), tokio::io::stdout()).await
    });
    // A read of stdin may still be waiting, and can't be cancelled: exit
    // rather than wait for it.
    std::process::exit(match served {
        Ok(()) => 0,
        Err(failure) => {
            eprintln!("{}", failure.to_json());
            i32::from(failure.code.exit)
        }
    })
}

pub struct Server<S> {
    pub source: Arc<S>,
    pub receiving: Arc<Receiving>,
    pub inbox: Arc<Inbox>,
    /// The folder the session runs in: the agent's identity there.
    pub folder: PathBuf,
    /// `PLOW_RECEIVE=off`: never receive, nor take the folder's lock.
    pub off: bool,
    /// What the session's plugin has shown by its inbox calls.
    pub plugin: watch::Sender<Plugin>,
}

/// Only a session whose plugin called at this server's protocol is the
/// agent: another plugin may lack what the server relies on, such as the
/// session's latch set up as the agent.
#[derive(Clone)]
pub enum Plugin {
    Unheard,
    /// With the last turn the plugin had taken when it first called: from an
    /// earlier server, if any.
    Current(Option<String>),
    /// Called at another protocol: why the session gets no turns or chats.
    Outdated(Failure),
}

impl<S: Source> Server<S> {
    /// Once the plugin called at this protocol, take the folder's lock,
    /// then hand the session its messages.
    pub async fn receive(self: Arc<Self>) {
        if self.off {
            return;
        }
        let mut plugin = self.plugin.subscribe();
        let heard =
            (plugin.wait_for(|p| !matches!(p, Plugin::Unheard)).await).map(|heard| heard.clone());
        let Ok(Plugin::Current(taken)) = heard else {
            return;
        };
        receive::run(
            self.source.clone(),
            self.receiving.clone(),
            self.inbox.clone(),
            &self.folder,
            taken,
        )
        .await
    }

    /// Answer each request on its own task, so an ask for the next turn
    /// holds up no other call. Once `input` ends, the requests already read
    /// are still answered.
    pub async fn serve(
        self: &Arc<Self>,
        input: impl AsyncRead + Unpin,
        mut output: impl AsyncWrite + Unpin,
    ) -> Result<(), Failure> {
        let io = |e: std::io::Error| {
            Failure::new(FAILED, "MCP stdio failed.".into()).detail("cause", e.to_string())
        };
        let (replies, mut written) = mpsc::unbounded_channel::<Value>();
        let reader = async move {
            let mut lines = BufReader::new(input).lines();
            while let Some(line) = lines.next_line().await.map_err(io)? {
                let server = self.clone();
                let replies = replies.clone();
                tokio::spawn(async move {
                    let reply = match serde_json::from_str::<Value>(&line) {
                        Ok(request) => server.handle(&request).await,
                        Err(e) => Some(json!({"jsonrpc": "2.0", "id": null,
                            "error": {"code": -32700, "message": format!("parse error: {e}")}})),
                    };
                    if let Some(reply) = reply {
                        let _ = replies.send(reply);
                    }
                });
            }
            // The writer ends once every request's task let go of its sender.
            drop(replies);
            Ok(())
        };
        let writer = async {
            while let Some(reply) = written.recv().await {
                output
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .map_err(io)?;
                output.flush().await.map_err(io)?;
            }
            Ok(())
        };
        tokio::try_join!(reader, writer).map(drop)
    }

    /// The reply to `request`; none for a notification.
    async fn handle(&self, request: &Value) -> Option<Value> {
        let id = request.get("id")?.clone();
        let params = &request["params"];
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "plow", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }),
            "ping" => json!({}),
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => {
                let called = self
                    .call(params["name"].as_str().unwrap_or_default(), params)
                    .await;
                let (text, failed) = match called {
                    Ok(result) => (result.to_string(), false),
                    Err(failure) => (failure.to_json(), true),
                };
                json!({"content": [{"type": "text", "text": text}], "isError": failed})
            }
            method => {
                return Some(json!({"jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": format!("unknown method {method}")}}));
            }
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    async fn call(&self, tool: &str, params: &Value) -> Result<Value, Failure> {
        if self.off {
            return Err(Failure::new(
                RECEIVING_OFF,
                "PLOW_RECEIVE=off is set, so plow does nothing in this session.".into(),
            )
            .next("Start Claude Code without PLOW_RECEIVE=off to use plow here."));
        }
        if tool == "inbox" {
            return self.inbox(params).await;
        }
        self.standing()?;
        // Plow is reached only from the folder's agent: a server still
        // finding out, as the agent is known, waits for its answer.
        self.source.client().await?;
        self.receiving.decided().await;
        self.standing()?;
        let args = &params["arguments"];
        let text = |name: &str| -> Result<&str, Failure> {
            args[name]
                .as_str()
                .ok_or_else(|| Failure::new(USAGE, format!("`{name}` is required, as a string.")))
        };
        match tool {
            "list_chats" => {
                let chats = self.source.client().await?.list_chats().await?;
                Ok(json!({"chats": chats}))
            }
            "read_chat" => {
                let limit = match args["limit"].as_u64() {
                    Some(limit @ 1..=100) => Some(limit as u8),
                    Some(_) => return Err(Failure::new(USAGE, "`limit` is 1 to 100.".into())),
                    None => None,
                };
                let client = self.source.client().await?;
                let chat = text("chat")?;
                let previous = self.inbox.last_read(chat);
                let page = client.read(chat, limit, args["before"].as_str()).await?;
                if args["before"].is_null()
                    && let Some(newest) = page.messages.first()
                {
                    self.inbox.presented(chat, previous.as_deref(), &newest.uid);
                }
                Ok(json!(page))
            }
            "send_message" => {
                let files: Vec<PathBuf> = match &args["files"] {
                    Value::Null => Vec::new(),
                    files => serde_json::from_value(files.clone()).map_err(|_| {
                        Failure::new(USAGE, "`files` is a list of file paths.".into())
                    })?,
                };
                let body = match (args["text"].as_str(), files.is_empty()) {
                    (Some(body), _) => body,
                    (None, false) => "",
                    (None, true) => text("text")?,
                };
                let client = self.source.client().await?;
                let chat = text("chat")?;
                let previous = self.inbox.last_read(chat);
                let cursor = match args.get("read_through") {
                    Some(_) => Some(text("read_through")?),
                    None => previous.as_deref(),
                };
                let message = match client.send(chat, body, &files, cursor).await {
                    Ok(message) => message,
                    Err(err) if err.code == crate::failure::code::unseen_messages => {
                        let newer = &err.details["newer"];
                        if let Some(uid) = newer
                            .as_array()
                            .and_then(|rows| rows.last())
                            .and_then(|m| m["uid"].as_str())
                        {
                            self.inbox.presented(chat, previous.as_deref(), uid);
                        }
                        return Ok(json!({"sent": false, "newer": newer}));
                    }
                    Err(err) => return Err(err),
                };
                // A courtesy: the message is sent either way.
                let _ = client.typing(chat, "stop").await;
                Ok(json!({"message": message}))
            }
            "create_chat" => {
                let members: Vec<String> = serde_json::from_value(args["members"].clone())
                    .map_err(|_| {
                        Failure::new(
                            USAGE,
                            "`members` is a list of phone numbers or emails.".into(),
                        )
                    })?;
                let trusted = args["trusted"].as_bool().unwrap_or(false);
                let (body, key) = (text("text")?, text("idempotency_key")?);
                let client = self.source.client().await?;
                Ok(json!(
                    client.create_chat(&members, body, trusted, key).await?
                ))
            }
            "get_attachment" => {
                let to = match args["to"].as_str() {
                    Some(to) => PathBuf::from(to),
                    None => crate::chat::files(),
                };
                let client = self.source.client().await?;
                let saved = (client.download(text("chat")?, text("attachment")?, &to)).await?;
                Ok(json!(saved))
            }
            "react" => {
                let remove = args["remove"].as_bool().unwrap_or(false);
                let client = self.source.client().await?;
                let chat = text("chat")?;
                let reacted =
                    (client.react(chat, text("message")?, args["emoji"].as_str(), remove)).await?;
                let _ = client.typing(chat, "stop").await;
                Ok(json!(reacted))
            }
            "typing" => {
                let chat = text("chat")?;
                self.source.client().await?.typing(chat, "start").await?;
                Ok(json!({"chat_uid": chat}))
            }
            _ => Err(Failure::new(USAGE, format!("No tool is named {tool:?}."))),
        }
    }

    /// Whether this session is its folder's agent: its plugin called at
    /// this protocol, and not turned away by another session's lock.
    fn standing(&self) -> Result<(), Failure> {
        match &*self.plugin.borrow() {
            Plugin::Unheard => {
                let message = "plow's plugin hasn't called its server in this session, so this session isn't the agent.";
                return Err(Failure::new(NEEDS_SETUP, message.into()).next(RESTART));
            }
            Plugin::Outdated(outdated) => return Err(outdated.clone()),
            Plugin::Current(_) => {}
        }
        match self.receiving.refused() {
            Some(refused) => Err(refused),
            None => Ok(()),
        }
    }

    /// The plugin's module: `next`, held open up to `wait` seconds for the
    /// turn on offer, or `ack` of the turn `id` it started; each with the
    /// `last` turn it took. A session that doesn't receive is told why.
    async fn inbox(&self, params: &Value) -> Result<Value, Failure> {
        let marker = params["_meta"]["claudecode/toolUseId"]
            .as_str()
            .unwrap_or_default();
        if !marker.starts_with(PLUGIN_CALL) {
            return Err(Failure::new(
                USAGE,
                "This tool is internal to plow's plugin: never call it.".into(),
            ));
        }
        let args = &params["arguments"];
        if args["protocol"].as_u64() != Some(PROTOCOL) {
            let message = format!(
                "plow's plugin in this session speaks protocol {}, and its server speaks {PROTOCOL}. {RESTART}",
                args["protocol"]
            );
            let outdated = Failure::new(NEEDS_SETUP, message)
                .next(RESTART)
                .detail("protocol", PROTOCOL);
            self.plugin.send_replace(Plugin::Outdated(outdated.clone()));
            return Err(outdated);
        }
        self.plugin.send_if_modified(|plugin| {
            let unheard = matches!(plugin, Plugin::Unheard);
            if unheard {
                *plugin = Plugin::Current(args["last"].as_str().map(str::to_owned));
            }
            unheard
        });
        self.standing()?;
        match args["op"].as_str() {
            Some("next") => {
                let wait = Duration::from_secs(args["wait"].as_u64().unwrap_or(0).min(LONGEST_ASK));
                let turn = self.inbox.next(wait).await;
                Ok(json!({"protocol": PROTOCOL, "turn": turn}))
            }
            Some("ack") => {
                self.inbox.ack(args["id"].as_str().unwrap_or_default());
                Ok(json!({"protocol": PROTOCOL}))
            }
            _ => Err(Failure::new(USAGE, "`op` is `next` or `ack`.".into())),
        }
    }
}

fn tools() -> Value {
    // Claude Code defers an MCP server's tools behind tool search, and an
    // agent that loads only send_message never sees typing: these two load
    // upfront (anthropic/alwaysLoad, Claude Code's MCP docs).
    let chat = json!({"type": "string", "description": "The chat's uid (`cht_…`)."});
    json!([
        {
            "name": "list_chats",
            "description": "The chats on this agent's line: each `uid`, `display_name`, `trusted` (the chat's trusted setting in Plow) and `participants`.",
            "inputSchema": {"type": "object", "properties": {}},
        },
        {
            "name": "read_chat",
            "description": "Latest arrivals first, with `next_before` for the previous page. Check sent times when messages conflict.",
            "inputSchema": {"type": "object", "required": ["chat"], "properties": {
                "chat": chat,
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "How many messages; Plow's default when left out."},
                "before": {"type": "string", "description": "A page's `next_before`: read the messages older than it."},
            }},
        },
        {
            "name": "send_message",
            "description": "Send `text` and `files` to a chat as the agent, once. Call typing on the chat first, as its own step before any other work, never in the same message as this send. If sent is false, nothing was delivered but files may have uploaded. Read `newer` and reconsider. Retry at most once, then wait for another turn. After `outcome_unknown`, read the chat before sending again; `repeat` means Plow held a copy of the agent's last message. In a group, a message's status stays `sent` and never becomes `delivered`: groups get no delivery receipts, and that is not a failure.",
            "inputSchema": {"type": "object", "required": ["chat"], "properties": {
                "chat": chat,
                "read_through": {"type": "string", "description": "Newest message id read, never a reaction id. Defaults to the last message presented in this session. Read the chat first if unsure."},
                "text": {"type": "string", "description": "Required unless `files` is given."},
                "files": {"type": "array", "items": {"type": "string"}, "maxItems": 4, "description": "Paths of up to four local files to send with it: photos, videos, audio or documents."},
            }},
            "_meta": {"anthropic/alwaysLoad": true},
        },
        {
            "name": "create_chat",
            "description": "Start a chat on the agent's line by texting `members` (E.164 numbers or iMessage emails; Plow adds the owner) `text`. This session receives the new chat like any other. After `outcome_unknown`, resend with the same `idempotency_key`, which can't text twice.",
            "inputSchema": {"type": "object", "required": ["members", "text", "idempotency_key"], "properties": {
                "members": {"type": "array", "items": {"type": "string"}},
                "text": {"type": "string"},
                "trusted": {"type": "boolean", "description": "Sets the chat's trusted setting in Plow; false when left out."},
                "idempotency_key": {"type": "string"},
            }},
        },
        {
            "name": "get_attachment",
            "description": "Save a file sent in a chat, by its attachment's `uid` from a message's `attachments`, and answer its `path`, `size_bytes`, `filename` and `content_type`.",
            "inputSchema": {"type": "object", "required": ["chat", "attachment"], "properties": {
                "chat": chat,
                "attachment": {"type": "string", "description": "The attachment's uid (`att_…`)."},
                "to": {"type": "string", "description": "The folder to save it in, made if missing; $PLOW_HOME/files (default ~/.plow/files) when left out."},
            }},
        },
        {
            "name": "typing",
            "description": "Show the agent typing in a chat. Call it once you are about to reply there, and again if you are still working after about a minute; skip it when you only react or stay silent. It lapses after about 90 seconds, and your send or reaction there clears it.",
            "inputSchema": {"type": "object", "required": ["chat"], "properties": {
                "chat": chat,
            }},
            "_meta": {"anthropic/alwaysLoad": true},
        },
        {
            "name": "react",
            "description": "Put `emoji` on a message as the agent, replacing the agent's own reaction there, or with `remove` take it off. Answers the message's `reactions` now. Safe to resend.",
            "inputSchema": {"type": "object", "required": ["chat", "message"], "properties": {
                "chat": chat,
                "message": {"type": "string", "description": "The message's uid (`msg_…`)."},
                "emoji": {"type": "string", "description": "One emoji. Required unless `remove`."},
                "remove": {"type": "boolean", "description": "Take the agent's reaction off instead; false when left out."},
            }},
        },
        {
            "name": "inbox",
            "description": "Internal to plow's plugin, which hands this session its messages: never call it.",
            "inputSchema": {"type": "object", "properties": {}},
        },
    ])
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};
    use tokio::task::JoinHandle;

    use super::*;
    use crate::claude::source::dir::Dir;

    /// A server on a chats folder, talked to as Claude Code would: its
    /// model, and its plugin.
    struct Session {
        to: DuplexStream,
        from: Lines<BufReader<DuplexStream>>,
        next_id: u64,
        tasks: [JoinHandle<()>; 2],
    }

    /// The folder every session here runs in.
    const FOLDER: &str = "/work/agent";

    impl Session {
        async fn start(home: &Path, chats: &Path) -> Session {
            Session::start_with(home, chats, false).await
        }

        /// `off`: started with `PLOW_RECEIVE=off`.
        async fn start_with(home: &Path, chats: &Path, off: bool) -> Session {
            Session::on(home, Dir::new(chats.to_path_buf()), off).await
        }

        /// A server on `source`, called by plow's plugin as the session
        /// starts.
        async fn on(home: &Path, source: impl Source, off: bool) -> Session {
            let mut session = Session::bare(home, source, off);
            session.plugin(json!({"op": "ack", "id": ""})).await;
            session
        }

        /// A server on `source` that no plugin has called.
        fn bare(home: &Path, source: impl Source, off: bool) -> Session {
            let server = Arc::new(Server {
                source: Arc::new(source),
                receiving: Arc::new(Receiving::new(home)),
                inbox: Arc::new(Inbox::new()),
                folder: FOLDER.into(),
                off,
                plugin: watch::Sender::new(Plugin::Unheard),
            });
            let receiving = tokio::spawn(server.clone().receive());
            let (to, server_in) = tokio::io::duplex(1 << 16);
            let (server_out, from) = tokio::io::duplex(1 << 16);
            let serving = tokio::spawn(async move {
                let _ = server.serve(server_in, server_out).await;
            });
            Session {
                to,
                from: BufReader::new(from).lines(),
                next_id: 0,
                tasks: [receiving, serving],
            }
        }

        /// The server ends, as when Claude Code exits or crashes.
        async fn end(self) {
            for task in self.tasks {
                task.abort();
                let _ = task.await;
            }
        }

        async fn request(&mut self, method: &str, params: Value) -> Value {
            self.next_id += 1;
            let request =
                json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
            self.to
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let line = self.from.next_line().await.unwrap().unwrap();
            serde_json::from_str(&line).unwrap()
        }

        /// A tool's answer, and whether it failed.
        async fn tool(&mut self, name: &str, arguments: Value, meta: &str) -> (Value, bool) {
            let params = json!({"name": name, "arguments": arguments,
                "_meta": {"claudecode/toolUseId": meta}});
            let reply = self.request("tools/call", params).await;
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            let failed = reply["result"]["isError"].as_bool().unwrap();
            (serde_json::from_str(text).unwrap(), failed)
        }

        /// The plugin's inbox call: its answer, and whether it failed.
        async fn plugin(&mut self, mut arguments: Value) -> (Value, bool) {
            arguments["protocol"] = json!(PROTOCOL);
            self.tool("inbox", arguments, "toolu_plugin_1").await
        }

        /// The turn on offer within 20 seconds, not acknowledged.
        async fn offered(&mut self) -> Value {
            let (answer, failed) = self.plugin(json!({"op": "next", "wait": 20})).await;
            assert!(!failed, "{answer}");
            answer["turn"].clone()
        }

        /// The next turn's text, acknowledged.
        async fn take(&mut self) -> Option<String> {
            let turn = self.offered().await;
            let turn = turn.as_object()?;
            self.plugin(json!({"op": "ack", "id": turn["id"]})).await;
            Some(turn["text"].as_str().unwrap().to_owned())
        }
    }

    /// Plow chat as `stub` serves it to the agent `agt_1`.
    fn live(stub: &crate::claude::stub::Stub) -> crate::claude::live::Live {
        let vars = [
            ("PLOW_API_BASE", stub.base.clone()),
            ("PLOW_AGENT_TOKEN", "tok".into()),
        ];
        let sources = crate::auth::Sources::from_vars(|name| {
            (vars.iter())
                .find(|(var, _)| *var == name)
                .map(|(_, value)| value.clone())
        });
        crate::claude::live::Live::new(sources)
    }

    /// Until `agent` took the note that it began receiving, and the
    /// receiving server's socket is ready: its cursors are kept.
    async fn connected(stub: &crate::claude::stub::Stub, agent: &mut Session) {
        let note = agent.take().await.unwrap();
        assert!(note.starts_with("Plow: this session started"), "{note}");
        ready(stub).await;
    }

    /// Until the socket is ready: the chats were listed again after it opened.
    async fn ready(stub: &crate::claude::stub::Stub) {
        let ready = || {
            let requests = stub.requests();
            let opened = requests.iter().position(|r| r.path.contains("/v1/ws?"));
            opened.is_some_and(|at| requests[at..].iter().any(|r| r.path == "/v1/chats"))
        };
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn sent_cursors(stub: &crate::claude::stub::Stub) -> Vec<Value> {
        let path = format!("/v1/chats/{}/messages", crate::claude::stub::CHAT);
        stub.requests()
            .into_iter()
            .filter(|r| r.method == "POST" && r.path == path)
            .map(|r| r.body["read_through"].clone())
            .collect()
    }

    #[tokio::test]
    async fn send_checks_the_read_cursor_and_shows_unseen_messages() {
        use crate::claude::stub::{CHAT, Stub};
        let stub = Stub::start("/plow");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let first = stub.inbound("Hello");
        stub.push(&first);
        assert!(agent.take().await.unwrap().contains("Hello"));
        let path = format!("/v1/chats/{CHAT}/messages");
        let refusal = json!({"sent":false,"newer":[{"uid":"msg_change","body":"Wait"}]});
        stub.answer("POST", &path, 409, refusal.clone());
        let send = json!({"chat": CHAT, "text": "Answer"});
        let (answer, failed) = agent.tool("send_message", send.clone(), "toolu_1").await;
        assert!(!failed, "{answer}");
        assert_eq!(sent_cursors(&stub), [first["uid"].clone()]);
        assert_eq!(answer, refusal);
        let mut delivered = first.clone();
        delivered["body"] = json!("Answer");
        delivered["direction"] = json!("outbound");
        stub.answer("POST", &path, 201, delivered);
        let (sent, failed) = agent.tool("send_message", send.clone(), "toolu_2").await;
        assert!(!failed, "{sent}");
        assert_eq!(sent["message"]["body"], "Answer");
        assert_eq!(sent_cursors(&stub)[1], "msg_change");
        stub.push(&stub.inbound("Still waiting"));
        let pending = agent.offered().await;
        assert!(pending["text"].as_str().unwrap().contains("Still waiting"));
        let last = stub.inbound("New plan");
        agent
            .tool("read_chat", json!({"chat":CHAT}), "toolu_3")
            .await;
        let older = json!({"chat":CHAT, "before":last["uid"]});
        let (_, failed) = agent.tool("read_chat", older, "toolu_older").await;
        assert!(!failed);
        agent.plugin(json!({"op":"ack","id":pending["id"]})).await;
        agent.tool("send_message", send, "toolu_4").await;
        assert_eq!(sent_cursors(&stub)[2], last["uid"]);
        let explicit = json!({"chat":CHAT,"text":"Reply","read_through":first["uid"]});
        agent.tool("send_message", explicit, "toolu_explicit").await;
        assert_eq!(sent_cursors(&stub)[3], first["uid"]);
    }

    #[tokio::test]
    async fn the_folders_agent_receives_plow_chat_and_its_tools_reach_plow() {
        use crate::claude::stub::{CHAT, Stub};
        let stub = Stub::start("/plow");
        stub.inbound("before this session");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;

        // Codes and links keep their underscores both ways.
        let hello = stub.inbound("CODE_1#STATE_2 then a_");
        stub.push(&hello);
        let text = agent.take().await.unwrap();
        assert!(
            text.starts_with(&format!(
                "<plow-message chat=\"{CHAT}\" message=\"msg_2\" from=\"owner\" name=\"Pat\" sent=\"2026-12-07T12:00:02Z\" age=\""
            )) && text.contains("\">CODE_1#STATE_2 then a_<"),
            "{text}"
        );
        let none = json!({"op": "next", "wait": 3});
        assert_eq!(agent.plugin(none.clone()).await.0["turn"], Value::Null);

        let (chats, failed) = agent.tool("list_chats", json!({}), "toolu_1").await;
        assert!(!failed, "{chats}");
        assert_eq!(chats["chats"][0]["uid"], CHAT);
        let (sent, failed) = (agent.tool(
            "send_message",
            json!({"chat": CHAT, "text": "https://plow.example/sign_in?code=CODE_1"}),
            "toolu_2",
        ))
        .await;
        assert!(!failed, "{sent}");
        assert_eq!(sent["message"]["direction"], "outbound");
        // Plow's socket tells of the agent's own sends too.
        stub.push(&sent["message"]);
        let (page, _) = agent
            .tool("read_chat", json!({"chat": CHAT, "limit": 5}), "toolu_3")
            .await;
        assert_eq!(
            page["messages"][0]["body"],
            "https://plow.example/sign_in?code=CODE_1"
        );
        let react = json!({"chat": CHAT, "message": "msg_2", "emoji": "👍"});
        let (reacted, failed) = agent.tool("react", react, "toolu_5").await;
        assert!(!failed, "{reacted}");
        assert_eq!(reacted["reactions"][0]["custom_emoji"], "👍");
        let read = json!({"chat": CHAT, "limit": 5});
        let (page, _) = agent.tool("read_chat", read, "toolu_8").await;
        assert_eq!(page["messages"][1]["reactions"], reacted["reactions"]);
        let (unsaid, failed) = (agent.tool(
            "react",
            json!({"chat": CHAT, "message": "msg_2"}),
            "toolu_6",
        ))
        .await;
        assert!(failed);
        assert_eq!(unsaid["error"]["code"], "usage");
        let photo = home.path().join("photo.png");
        fs::write(&photo, "png").unwrap();
        let send = json!({"chat": CHAT, "files": [photo]});
        let (sent, failed) = agent.tool("send_message", send, "toolu_7").await;
        assert!(!failed, "{sent}");
        assert_eq!(sent["message"]["attachments"][0]["filename"], "photo.png");
        stub.push(&sent["message"]);
        // Its own send starts no turn.
        assert_eq!(agent.plugin(none).await.0["turn"], Value::Null);

        // A file someone sent, saved where the agent asks.
        stub.inbound_file(Some("map.jpg"), b"jpg");
        let get = json!({"chat": CHAT, "attachment": "att_1", "to": home.path()});
        let (saved, failed) = agent.tool("get_attachment", get, "toolu_5").await;
        assert!(!failed, "{saved}");
        assert_eq!(fs::read(home.path().join("att_1.jpg")).unwrap(), b"jpg");

        // A later server's tools wait for its answer from the lock, even
        // one called before it has one.
        let mut other = Session::on(home.path(), live(&stub), false).await;
        let sends = || {
            (stub.requests().iter())
                .filter(|r| r.method == "POST")
                .count()
        };
        let before = sends();
        let send = json!({"chat": CHAT, "text": "Me too."});
        let (refused, failed) = other.tool("send_message", send, "toolu_4").await;
        assert!(failed);
        assert_eq!(refused["error"]["code"], "folder_in_use");
        assert_eq!(sends(), before);
    }

    #[tokio::test]
    async fn a_reaction_added_is_a_turn_quoting_its_message_and_one_removed_is_none() {
        use crate::claude::stub::{CHAT, Stub};
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let send = json!({"chat": CHAT, "text": "Shall I book it?"});
        let (sent, _) = agent.tool("send_message", send, "toolu_1").await;
        let message = &sent["message"]["uid"];
        let latest = stub.inbound("Hold on");
        agent.tool("read_chat", json!({"chat":CHAT}), "read").await;
        let pat = json!({"type": "member", "role": "owner", "display_name": "Pat"});
        let cedar =
            json!({"type": "agent", "relationship": "peer", "line": {"display_name": "Cedar"}});
        let frames = [
            ("evt_1", "reaction_removed", "love", &pat),
            ("evt_2", "reaction_added", "like", &pat),
            ("evt_3", "reaction_added", "love", &pat),
            ("evt_4", "reaction_added", "laugh", &cedar),
        ];
        for (id, event, kind, actor) in frames {
            let reaction = json!({"uid": "rct_9", "type": kind, "actor": actor});
            let data = json!({"chat_uid": CHAT, "message_uid": message, "reaction": reaction});
            stub.frame(&json!({"event_id": id, "event_type": event, "data": data}));
        }
        // A replaced reaction keeps its uid, and is a turn of its own.
        let uid = message.as_str().unwrap();
        // An agent is named by its line.
        let turns = [
            ("evt_2", "owner\" name=\"Pat", "👍"),
            ("evt_3", "owner\" name=\"Pat", "❤️"),
            ("evt_4", "agent\" name=\"Cedar", "😂"),
        ];
        for (event, from, emoji) in turns {
            let turn = agent.offered().await;
            assert_eq!(turn["id"], format!("{CHAT}/{uid}/{event}"));
            assert!(
                turn["text"].as_str().unwrap().starts_with(&format!(
                    "<plow-message chat=\"{CHAT}\" message=\"{uid}\" from=\"{from}\" reaction=\"{emoji}\">Shall I book it?</plow-message>\nThis is a reaction"
                )),
                "{turn}"
            );
            agent.plugin(json!({"op": "ack", "id": turn["id"]})).await;
        }
        let reply = json!({"chat":CHAT, "text":"Okay"});
        agent.tool("send_message", reply, "toolu_reply").await;
        assert_eq!(sent_cursors(&stub)[1], latest["uid"]);
        let none = json!({"op": "next", "wait": 3});
        assert_eq!(agent.plugin(none).await.0["turn"], Value::Null);
    }

    #[tokio::test]
    async fn a_group_message_comes_with_the_group_its_trust_and_members() {
        use crate::claude::stub::{CHAT, LINE, Stub};
        let stub = Stub::start("");
        stub.chat(
            true,
            json!([
                {"type": "member", "uid": "cp_pat", "role": "owner", "display_name": "Pat"},
                {"type": "member", "uid": "cp_lee", "role": "member", "display_name": "Lee"},
                {"type": "agent", "relationship": "self", "line": {"uid": LINE, "display_name": "Aspen"}},
                {"type": "agent", "relationship": "peer", "line": {"uid": "ln_2", "display_name": "Cedar"}},
                // Each other agent is named with whose it is: its own name over its line's.
                {"type": "agent", "relationship": "peer", "name": "Spruce", "line": {"display_name": "Willow"}, "represents_participant_uid": "cp_pat"},
                {"type": "agent", "relationship": "peer", "line": {"display_name": "Ash"}, "represents_participant_uid": "cp_lee"},
            ]),
        );
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let hello = stub.inbound("Morning, all");
        stub.push(&hello);
        let text = agent.take().await.unwrap();
        assert!(
            text.starts_with(&format!(
                "<plow-message chat=\"{CHAT}\" message=\"msg_1\" from=\"owner\" name=\"Pat\" sent=\"2026-12-07T12:00:01Z\" age=\""
            )) && text.contains(
                " group=\"true\" trusted=\"true\" members=\"Pat (owner), Lee, Cedar (agent), Spruce (agent, Pat's), Ash (agent, Lee's)\">Morning, all</plow-message>\nThis is a group: reply only to"
            ),
            "{text}"
        );
        let (chats, _) = agent.tool("list_chats", json!({}), "toolu_1").await;
        assert_eq!(chats["chats"][0]["trusted"], true);
    }

    #[tokio::test]
    async fn a_messages_files_are_saved_before_its_turn_and_named_in_it() {
        use crate::claude::stub::{CHAT, Stub};
        let stub = Stub::start("/plow");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let photo = stub.inbound_file(Some("map.jpg"), b"jpg");
        let odd = stub.inbound_file(Some("notes.t xt\""), b"txt");
        let mut lost = stub.inbound_file(Some("scan.pdf"), b"pdf");
        lost["attachments"][0]["url"] = Value::Null;
        lost["attachments"][0]["status"] = "failed".into();
        let page =
            json!({"object": "list", "data": [lost, odd, photo], "has_more": false, "url": ""});
        stub.answer("GET", &format!("/v1/chats/{CHAT}/messages"), 200, page);
        stub.push(&photo);

        // All three waited, so they are one turn, each file in its own tag.
        let files = home.path().join("files");
        let text = agent.take().await.unwrap();
        let path = files.join("att_1.jpg");
        assert!(
            text.contains(&format!(" file=\"{}\"></plow-message>\n<", path.display())),
            "{text}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"jpg");
        // A sender's filename can't put a space or a quote in the path.
        assert!(
            text.contains(&format!(" file=\"{}\">", files.join("att_2").display())),
            "{text}"
        );
        assert_eq!(fs::read(files.join("att_2")).unwrap(), b"txt");
        assert_eq!(text.matches(" file=").count(), 2, "{text}");
        assert!(
            text.contains(
                "</plow-message>\nThe file att_3 wasn't saved: Plow has no link to att_3's bytes"
            ),
            "{text}"
        );
        assert!(!files.join("att_3.pdf").exists());

        let fetches: Vec<_> = (stub.requests().into_iter())
            .filter(|r| r.path.contains("/content?"))
            .map(|r| r.authorization)
            .collect();
        assert_eq!(
            fetches,
            [
                Some("Bearer tok".to_string()),
                Some("Bearer tok".to_string())
            ]
        );
    }

    #[tokio::test]
    async fn the_agent_shows_typing_when_it_says_so_and_its_send_or_reaction_clears_it() {
        use crate::claude::stub::{CHAT, Stub};
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let typing = || {
            (stub.requests().iter())
                .filter(|r| r.path == format!("/v1/chats/{CHAT}/typing"))
                .map(|r| r.body["action"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };

        let hello = stub.inbound("Hello");
        stub.push(&hello);
        let turn = agent.offered().await;
        agent.plugin(json!({"op": "ack", "id": turn["id"]})).await;
        // A message handed over starts nothing: a turn that only reacts or
        // stays silent never shows typing.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(typing(), Vec::<String>::new());

        let (shown, failed) = agent.tool("typing", json!({"chat": CHAT}), "toolu_1").await;
        assert!(!failed, "{shown}");
        assert_eq!(shown, json!({"chat_uid": CHAT}));
        assert_eq!(typing(), ["start"]);
        let react = json!({"chat": CHAT, "message": hello["uid"], "emoji": "👍"});
        let (reacted, failed) = agent.tool("react", react, "toolu_2").await;
        assert!(!failed, "{reacted}");
        assert_eq!(typing(), ["start", "stop"]);

        agent.tool("typing", json!({"chat": CHAT}), "toolu_3").await;
        let send = json!({"chat": CHAT, "text": "Hi"});
        let (sent, failed) = agent.tool("send_message", send, "toolu_4").await;
        assert!(!failed, "{sent}");
        assert_eq!(typing(), ["start", "stop", "start", "stop"]);

        let (bad, failed) = (agent.tool("typing", json!({"chat": "../x"}), "toolu_5")).await;
        assert!(failed, "{bad}");
    }

    #[tokio::test]
    async fn a_token_file_replaced_mid_session_is_used_from_the_next_connect() {
        use crate::claude::stub::Stub;
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let token = home.path().join("token");
        fs::write(&token, "one").unwrap();
        let vars = [
            ("PLOW_API_BASE", stub.base.clone()),
            ("PLOW_TOKEN_FILE", token.display().to_string()),
        ];
        let sources = crate::auth::Sources::from_vars(|name| {
            (vars.iter())
                .find(|(var, _)| *var == name)
                .map(|(_, value)| value.clone())
        });
        let mut agent =
            Session::on(home.path(), crate::claude::live::Live::new(sources), false).await;
        connected(&stub, &mut agent).await;
        fs::write(&token, "two").unwrap();
        stub.drop_sockets();
        agent.take().await.unwrap();
        // The reconnect reads every chat again, with the token it found.
        let read_with_two = || {
            (stub.requests().iter()).any(|r| {
                r.path.starts_with("/v1/chats") && r.authorization.as_deref() == Some("Bearer two")
            })
        };
        for _ in 0..500 {
            if read_with_two() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(read_with_two(), "{:?}", stub.requests());
        let (chats, failed) = agent.tool("list_chats", json!({}), "toolu_1").await;
        assert!(!failed, "{chats}");
        let last = stub.requests().pop().unwrap();
        assert_eq!(last.authorization.as_deref(), Some("Bearer two"));
    }

    /// Each time receiving begins, at start or after a drop, the session is
    /// told what it may have missed, with the times it knows.
    #[tokio::test]
    async fn the_session_is_told_when_it_began_receiving_and_what_it_may_have_missed() {
        use crate::claude::stub::Stub;
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let tail = " may not have been shown to you. Check your chats with list_chats and read_chat, and reply to what is still open and meant for you, following the usual rules for groups. A reply of yours in a chat doesn't mean you saw every text in it.";
        // A new agent, texted before its first session: the note comes first.
        crate::claude::seed(home.path(), Path::new(FOLDER), &stub.base, "agt_1").unwrap();
        stub.inbound("Are you there?");
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        let start = agent.take().await.unwrap();
        println!("first start: {start}");
        let new = format!(
            ". Texts sent before then, since the agent was created at 2026-12-07T11:59:00Z,{tail}"
        );
        assert!(start.ends_with(&new), "{start}");
        assert!(agent.take().await.unwrap().contains(">Are you there?<"));
        ready(&stub).await;

        stub.drop_sockets();
        let again = agent.take().await.unwrap();
        println!("reconnect: {again}");
        let dropped =
            "Plow: this session's connection to Plow dropped, so it wasn't receiving texts from 20";
        assert!(again.starts_with(dropped), "{again}");
        let then = format!("Z. Texts sent then{tail}");
        assert!(again.ends_with(&then), "{again}");

        agent.end().await;
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        let restart = agent.take().await.unwrap();
        println!("restart: {restart}");
        let old = format!(". Texts sent before then, while no session here received them,{tail}");
        assert!(restart.ends_with(&old), "{restart}");
    }

    /// The start note is timed once the cursors are kept: a text that came
    /// while the server started, taken as history, is before that time.
    #[tokio::test]
    async fn the_start_note_is_timed_after_the_cursors_are_kept() {
        use crate::claude::stub::Stub;
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let source = live(&stub);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let sent = jiff::Timestamp::now().round(jiff::Unit::Second).unwrap();
        stub.inbound("while it started");
        let mut agent = Session::on(home.path(), source, false).await;
        let note = agent.take().await.unwrap();
        let rest = note.strip_prefix("Plow: this session started receiving texts at ");
        let at = rest.and_then(|rest| rest.split_once('.')).unwrap().0;
        assert!(at.parse::<jiff::Timestamp>().unwrap() >= sent, "{note}");
    }

    /// A reconnect while the start note waits for the plugin is told before
    /// the texts it read back.
    #[tokio::test]
    async fn a_reconnect_while_the_start_note_waits_is_told_before_the_texts() {
        use crate::claude::stub::Stub;
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let source = live(&stub);
        let ready = source.ready.clone();
        let mut agent = Session::on(home.path(), source, false).await;
        let start = agent.offered().await;
        ready.notified().await;
        stub.drop_sockets();
        stub.inbound("while it was down");
        ready.notified().await;
        agent.plugin(json!({"op": "ack", "id": start["id"]})).await;
        let next = agent.take().await.unwrap();
        assert!(
            next.starts_with("Plow: this session's connection"),
            "{next}"
        );
        assert!(agent.take().await.unwrap().contains(">while it was down<"));
    }

    #[tokio::test]
    async fn every_message_after_the_cursor_arrives_however_many_came() {
        use crate::claude::stub::Stub;
        let stub = Stub::start("");
        stub.inbound("seen");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let mut last = Value::Null;
        for n in 1..=101 {
            last = stub.inbound(&format!("number {n}"));
        }
        stub.push(&last);
        let text = agent.take().await.unwrap();
        let bodies: Vec<&str> = (text.split("</plow-message>"))
            .filter_map(|tag| Some(tag.rsplit_once("\">")?.1))
            .collect();
        let sent: Vec<String> = (1..=101).map(|n| format!("number {n}")).collect();
        assert_eq!(bodies, sent, "{text}");
    }

    /// Plow sorts a chat by when each message was sent, and someone's may
    /// reach it after the agent's own later one.
    #[tokio::test]
    async fn a_message_sent_before_the_agents_own_but_arriving_after_it_is_a_turn_once() {
        use crate::claude::stub::{CHAT, Stub};
        let stub = Stub::start("");
        let home = tempfile::tempdir().unwrap();
        let mut agent = Session::on(home.path(), live(&stub), false).await;
        connected(&stub, &mut agent).await;
        let asked = stub.inbound("May it approve these?");
        let send = json!({"chat": CHAT, "text": "Sent to the guest."});
        agent.tool("send_message", send, "toolu_1").await;
        // Read with the agent's own message after it, so past both.
        stub.push(&asked);
        assert!(agent.take().await.unwrap().contains(">May it"));

        let (_, failed) = agent
            .tool("read_chat", json!({"chat":CHAT}), "toolu_read")
            .await;
        assert!(!failed);
        let late = stub.inbound_late("Yes it can.");
        stub.push(&late);
        let text = agent.take().await.expect("the late message is a turn");
        assert!(text.contains(">Yes it can.<"), "{text}");
        assert!(!text.contains(">May it"), "{text}");
        let (_, failed) = agent
            .tool("read_chat", json!({"chat":CHAT}), "toolu_reread")
            .await;
        assert!(!failed);
        agent
            .tool(
                "send_message",
                json!({"chat":CHAT,"text":"Thanks"}),
                "toolu_2",
            )
            .await;
        assert_eq!(sent_cursors(&stub)[1], late["uid"]);
        let none = json!({"op": "next", "wait": 3});
        assert_eq!(agent.plugin(none).await.0["turn"], Value::Null);
        // Nor does the next server in the folder hand any of them over again.
        agent.end().await;
        let mut next = Session::on(home.path(), live(&stub), false).await;
        assert!(next.take().await.unwrap().starts_with("Plow: this session"));
        stub.push(&stub.inbound("Thanks."));
        let text = next.take().await.unwrap();
        assert!(text.contains(">Thanks.<"), "{text}");
        assert_eq!(text.matches("<plow-message ").count(), 1, "{text}");
    }

    /// The newest page ends on the late message, or just before it.
    #[tokio::test]
    async fn a_late_message_at_the_newest_pages_end_still_arrives() {
        use crate::claude::stub::Stub;
        for since in [98, 99] {
            let stub = Stub::start("");
            let home = tempfile::tempdir().unwrap();
            let mut agent = Session::on(home.path(), live(&stub), false).await;
            connected(&stub, &mut agent).await;
            for body in ["first", "second"] {
                stub.push(&stub.inbound(body));
                assert!(agent.take().await.unwrap().contains(body));
            }
            stub.inbound_late("late");
            let mut last = Value::Null;
            for n in 1..=since {
                last = stub.inbound(&format!("number {n}"));
            }
            stub.push(&last);
            let text = agent.take().await.unwrap();
            assert!(text.contains(">late<"), "{since}: {text}");
            assert_eq!(text.matches("<plow-message ").count(), since + 1, "{text}");
        }
    }

    /// Without a credential, Plow's tools say so and the server keeps serving.
    #[tokio::test]
    async fn without_a_credential_the_tools_answer_no_credential() {
        use crate::auth::Sources;
        use crate::claude::live::Live;
        let home = tempfile::tempdir().unwrap();
        let plow_home = home.path().join("plow").display().to_string();
        let sources = Sources::from_vars(|name| (name == "PLOW_HOME").then(|| plow_home.clone()));
        let mut session = Session::on(home.path(), Live::new(sources), false).await;
        for id in ["toolu_1", "toolu_2"] {
            let (answer, failed) = session.tool("list_chats", json!({}), id).await;
            assert!(failed);
            assert_eq!(answer["error"]["code"], "no_credential");
        }
    }

    fn say(chats: &Path, chat: &str, uid: &str, direction: &str, body: &str) {
        let sender = match direction {
            "inbound" => json!({"type": "member", "role": "owner", "name": "Ann"}),
            _ => json!({"type": "agent", "name": "test"}),
        };
        let line = json!({"uid": uid, "chat_uid": chat, "direction": direction, "body": body,
            "sender": sender, "created_at": "2026-12-07T12:00:00Z"});
        let path = chats.join(format!("{chat}.jsonl"));
        let mut all = fs::read_to_string(&path).unwrap_or_default();
        all.push_str(&format!("{line}\n"));
        fs::write(path, all).unwrap();
    }

    fn folders() -> (tempfile::TempDir, tempfile::TempDir) {
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
    }

    /// Lets each server's start (the agent, the lock) happen.
    async fn settle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_session_in_a_folder_gets_every_chats_inbound_messages_and_another_is_refused()
     {
        let (home, chats) = folders();
        say(chats.path(), "c1", "m1", "inbound", "before receiving");
        say(chats.path(), "c2", "n1", "inbound", "before receiving");
        let mut first = Session::start(home.path(), chats.path()).await;
        settle().await;
        let mut second = Session::start(home.path(), chats.path()).await;
        settle().await;

        say(chats.path(), "c1", "m2", "inbound", "hello");
        say(chats.path(), "c1", "m3", "outbound", "my own reply");
        say(chats.path(), "c2", "n2", "inbound", "from the other chat");
        let text = first.take().await.unwrap();
        assert!(
            text.starts_with("<plow-message chat=\"c1\" message=\"m2\" from=\"owner\""),
            "{text}"
        );
        assert!(
            first
                .take()
                .await
                .unwrap()
                .contains(">from the other chat<")
        );
        assert_eq!(first.take().await, None);

        let (refused, failed) = second.plugin(json!({"op": "next", "wait": 20})).await;
        assert!(failed);
        assert_eq!(refused["error"]["code"], json!("folder_in_use"));
        assert!(
            refused["error"]["next"]
                .as_str()
                .unwrap()
                .contains("claude --resume")
        );
    }

    /// Setup seeds an empty record for an agent it just made: the owner's
    /// reply to its greeting, sent before its first session, is delivered,
    /// not history.
    #[tokio::test(start_paused = true)]
    async fn a_new_agents_first_session_gets_what_came_before_it() {
        let (home, chats) = folders();
        say(
            chats.path(),
            "c1",
            "m1",
            "outbound",
            "Hey! I'm Robin, your new agent. You can text me here anytime.",
        );
        say(chats.path(), "c1", "m2", "inbound", "hi Robin");
        let base = format!("dir:{}", chats.path().display());
        super::super::seed(home.path(), Path::new(FOLDER), &base, "agt_test").unwrap();
        let mut first = Session::start(home.path(), chats.path()).await;
        settle().await;
        assert!(first.take().await.unwrap().contains(">hi Robin<"));
        assert_eq!(first.take().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_next_session_after_the_holder_dies_neither_replays_nor_skips() {
        let (home, chats) = folders();
        say(chats.path(), "c1", "m1", "inbound", "zero");
        let mut first = Session::start(home.path(), chats.path()).await;
        settle().await;
        say(chats.path(), "c1", "m2", "inbound", "one");
        assert!(first.take().await.unwrap().contains(">one<"));
        say(chats.path(), "c1", "m3", "inbound", "two");
        // The second message is on offer, not acknowledged, when it dies,
        // and a chat appears while it waits.
        let offered = first.offered().await;
        assert_eq!(offered["id"], json!("c1/m3"));
        say(chats.path(), "c2", "n1", "inbound", "a new chat");
        settle().await;
        first.end().await;

        let mut next = Session::start(home.path(), chats.path()).await;
        settle().await;
        let again = next.offered().await;
        // The same turn, by the same id: a plugin that took it only acks it.
        assert_eq!(again["id"], offered["id"]);
        assert!(next.take().await.unwrap().contains(">two<"));
        assert!(next.take().await.unwrap().contains(">a new chat<"));
        assert_eq!(next.take().await, None);
    }

    /// The agent sees everything a chat has waiting, and when each message
    /// was sent, before it answers any of it.
    #[tokio::test(start_paused = true)]
    async fn what_waited_in_a_chat_while_no_one_received_is_one_turn_with_each_sent_time() {
        let (home, chats) = folders();
        say(chats.path(), "c1", "m1", "inbound", "zero");
        let first = Session::start(home.path(), chats.path()).await;
        settle().await;
        first.end().await;
        say(chats.path(), "c1", "m2", "inbound", "are you here?");
        say(chats.path(), "c1", "m3", "outbound", "yes");
        say(chats.path(), "c1", "m4", "inbound", "never mind");

        let mut next = Session::start(home.path(), chats.path()).await;
        let text = next.take().await.unwrap();
        let (asked, settled) = (text.find(">are you here?<"), text.find(">never mind<"));
        assert!(asked.is_some() && asked < settled, "{text}");
        assert!(
            text.contains("arrival order") && text.contains("sent times"),
            "{text}"
        );
        let sent = " sent=\"2026-12-07T12:00:00Z\" age=\"";
        assert_eq!(text.matches(sent).count(), 2, "{text}");
        assert_eq!(text.matches("Reply with send_message").count(), 1, "{text}");
        assert_eq!(next.take().await, None);
    }

    /// The server died before the ack of a turn the session took: what came
    /// since is a turn without the messages already taken.
    #[tokio::test(start_paused = true)]
    async fn a_turn_taken_but_never_acknowledged_is_not_repeated_with_what_came_since() {
        let (home, chats) = folders();
        say(chats.path(), "c1", "m1", "inbound", "zero");
        let mut first = Session::start(home.path(), chats.path()).await;
        settle().await;
        say(chats.path(), "c1", "m2", "inbound", "book it");
        let taken = first.offered().await;
        first.end().await;
        // Sent before the taken one, but arriving after it was taken.
        say(chats.path(), "c1", "late", "inbound", "for two");
        let path = chats.path().join("c1.jsonl");
        let history = fs::read_to_string(&path).unwrap();
        let mut lines: Vec<&str> = history.lines().collect();
        lines.swap(1, 2);
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        say(chats.path(), "c1", "m3", "inbound", "thanks");
        // Another chat's turn, taken first, doesn't hide the one before.
        say(chats.path(), "c0", "n1", "inbound", "a new chat");

        let source = Dir::new(chats.path().to_path_buf());
        let mut second = Session::bare(home.path(), source, false);
        let ask = |last: &Value| json!({"op": "next", "wait": 20, "last": last});
        let (other, _) = second.plugin(ask(&taken["id"])).await;
        let other = &other["turn"]["id"];
        assert_eq!(*other, "c0/n1");
        second.plugin(json!({"op": "ack", "id": other})).await;
        settle().await;
        // Nor does that server ending too, before this chat's turn is taken.
        second.end().await;
        let source = Dir::new(chats.path().to_path_buf());
        let mut third = Session::bare(home.path(), source, false);
        let (answer, _) = third.plugin(ask(other)).await;
        let text = answer["turn"]["text"].as_str().unwrap();
        assert!(text.contains(">for two<"), "{text}");
        assert!(text.contains(">thanks<"), "{text}");
        assert!(!text.contains(">book it<"), "{text}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_session_stays_refused_after_the_lock_frees() {
        let (home, chats) = folders();
        let first = Session::start(home.path(), chats.path()).await;
        settle().await;
        let mut refused = Session::start(home.path(), chats.path()).await;
        settle().await;
        first.end().await;
        settle().await;
        say(chats.path(), "c1", "m1", "inbound", "hello");
        let (answer, failed) = refused.plugin(json!({"op": "next", "wait": 20})).await;
        assert!(failed);
        assert_eq!(answer["error"]["code"], json!("folder_in_use"));
        // Only a server started now takes it, from the chat's first message.
        let mut next = Session::start(home.path(), chats.path()).await;
        settle().await;
        say(chats.path(), "c1", "m2", "inbound", "again");
        assert!(next.take().await.unwrap().contains(">hello<"));
        assert!(next.take().await.unwrap().contains(">again<"));
    }

    /// The receiving folder made read-only (`true`) or writable again.
    fn read_only(home: &Path, read_only: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if read_only { 0o555 } else { 0o755 };
        let receive = home.join("claude/receive");
        fs::set_permissions(receive, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn an_acknowledged_turn_whose_cursor_cant_be_kept_holds_back_every_later_one() {
        let (home, chats) = folders();
        say(chats.path(), "c1", "m0", "inbound", "zero");
        say(chats.path(), "c2", "n0", "inbound", "zero");
        let mut receiver = Session::start(home.path(), chats.path()).await;
        settle().await;
        read_only(home.path(), true);
        say(chats.path(), "c2", "n1", "inbound", "one");
        assert!(receiver.take().await.unwrap().contains(">one<"));
        // A later turn of an earlier chat, offered now, would make the
        // plugin forget n1 and submit it twice.
        say(chats.path(), "c1", "m1", "inbound", "two");
        let held = receiver.offered().await;
        read_only(home.path(), false);
        assert_eq!(held, Value::Null);
        assert!(receiver.take().await.unwrap().contains(">two<"));
        assert_eq!(receiver.offered().await, Value::Null);
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_with_receiving_off_never_receives_nor_takes_the_lock() {
        let (home, chats) = folders();
        let mut off = Session::start_with(home.path(), chats.path(), true).await;
        settle().await;
        say(chats.path(), "c1", "m1", "inbound", "hello");
        let (refused, failed) = off.plugin(json!({"op": "next", "wait": 20})).await;
        assert!(failed);
        assert_eq!(refused["error"]["code"], json!("receiving_off"));
        // An older plugin is told the same, and stops as quietly.
        let old = json!({"op": "next", "protocol": 1});
        let (refused, _) = off.tool("inbox", old, "toolu_plugin_2").await;
        assert_eq!(refused["error"]["code"], json!("receiving_off"));
        let mut on = Session::start(home.path(), chats.path()).await;
        settle().await;
        say(chats.path(), "c1", "m2", "inbound", "again");
        assert!(on.take().await.unwrap().contains(">again<"));
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_plugin_may_call_the_inbox_and_only_at_its_protocol() {
        let (home, chats) = folders();
        let mut session = Session::start(home.path(), chats.path()).await;
        let (answer, failed) = session
            .tool(
                "inbox",
                json!({"op": "next", "protocol": PROTOCOL}),
                "toolu_01abc",
            )
            .await;
        assert!(failed);
        assert_eq!(answer["error"]["code"], json!("usage"));
    }

    /// A session is the agent only once its plugin called at this protocol.
    /// 1 is the plugin before its latch setup: a session that loaded it
    /// would run latch as the owner. None: a plugin that never called.
    #[tokio::test(start_paused = true)]
    async fn a_session_whose_plugin_is_outdated_or_silent_neither_receives_nor_reads_chats() {
        for protocol in [None, Some(1), Some(99)] {
            let (home, chats) = folders();
            let source = Dir::new(chats.path().to_path_buf());
            let mut session = Session::bare(home.path(), source, false);
            if let Some(protocol) = protocol {
                let args = json!({"op": "next", "protocol": protocol});
                let (answer, failed) = session.tool("inbox", args, "toolu_plugin_1").await;
                assert!(failed);
                assert_eq!(answer["error"]["code"], json!("needs_setup"));
                assert_eq!(answer["error"]["protocol"], json!(PROTOCOL));
            }
            settle().await;
            let (answer, failed) = session.tool("list_chats", json!({}), "toolu_2").await;
            assert!(failed, "{protocol:?}");
            assert_eq!(answer["error"]["code"], json!("needs_setup"));
            // Nor did it take the folder's lock: a session with this plugin
            // receives here.
            let mut agent = Session::start(home.path(), chats.path()).await;
            settle().await;
            say(chats.path(), "c1", "m1", "inbound", "hello");
            assert!(
                agent.take().await.unwrap().contains(">hello<"),
                "{protocol:?}"
            );
        }
    }

    #[tokio::test]
    async fn every_request_read_before_input_ends_is_answered() {
        let (home, chats) = folders();
        let server = Arc::new(Server {
            source: Arc::new(Dir::new(chats.path().to_path_buf())),
            receiving: Arc::new(Receiving::new(home.path())),
            inbox: Arc::new(Inbox::new()),
            folder: FOLDER.into(),
            off: false,
            plugin: watch::Sender::new(Plugin::Unheard),
        });
        let input = (1..=3)
            .map(|id| format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/list\"}}\n"))
            .collect::<String>();
        let mut output = Vec::new();
        server.serve(input.as_bytes(), &mut output).await.unwrap();
        assert_eq!(String::from_utf8(output).unwrap().lines().count(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn notifications_get_no_reply_and_the_tools_have_their_names() {
        let (home, chats) = folders();
        let mut session = Session::start(home.path(), chats.path()).await;
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        session
            .to
            .write_all(format!("{note}\n").as_bytes())
            .await
            .unwrap();
        let listed = session.request("tools/list", json!({})).await;
        // Claude Code defers MCP tools behind tool search, so an agent that
        // loads only send_message never sees typing: both load upfront.
        let tools: Vec<(&str, bool)> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| {
                let upfront = tool["_meta"]["anthropic/alwaysLoad"] == true;
                (tool["name"].as_str().unwrap(), upfront)
            })
            .collect();
        assert_eq!(
            tools,
            [
                ("list_chats", false),
                ("read_chat", false),
                ("send_message", true),
                ("create_chat", false),
                ("get_attachment", false),
                ("typing", true),
                ("react", false),
                ("inbox", false),
            ]
        );
    }

    /// Claude Code puts these in the session's system prompt.
    #[tokio::test(start_paused = true)]
    async fn the_instructions_say_a_sender_is_answered_with_send_message() {
        let (home, chats) = folders();
        let mut session = Session::start(home.path(), chats.path()).await;
        let started = session
            .request("initialize", json!({"protocolVersion": "2025-06-18"}))
            .await;
        let instructions = started["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("Plow agent"), "{instructions}");
        assert!(
            instructions.contains("can't see this session: answer with send_message"),
            "{instructions}"
        );
        // Who sent what is the tag's to say; what that allows is the agent's
        // own instructions' to decide.
        for word in ["authority", "approval"] {
            assert!(!instructions.contains(word), "{instructions}");
        }
    }
}
