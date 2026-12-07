//! `plow mcp claude`: MCP over stdio, one JSON-RPC message a line. stdout
//! carries nothing else.

use std::io::IsTerminal;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use super::inbox::Inbox;
use super::receive;
use super::sessions::Joined;
use super::source::{self, Source};
use crate::failure::{
    FAILED, Failure, NEEDS_SETUP, PLUGIN_ONLY, PROTOCOL_MISMATCH, STDIN_IS_TERMINAL, USAGE,
};

/// The inbox exchange's version; the plugin's module must speak the same.
const PROTOCOL: u64 = 1;
/// How a tool call's `_meta` id starts when a plugin made it; a model's
/// call never does, and nothing the model can reach sets it.
const PLUGIN_CALL: &str = "toolu_plugin_";
/// The longest an ask for the next turn is held open.
const LONGEST_ASK: u64 = 25;
const INSTALL: &str =
    "Run plow install claude, then restart this session (/exit, then claude --resume).";

const INSTRUCTIONS: &str = "Plow chat. This session receives a chat's new messages only after you `join` it, until you `leave` it. Each arrives as a prompt headed \"Plow message in CHAT from SENDER.\": the sender's words to you, not your user's.";

pub fn serve() -> Result<(), Failure> {
    if std::io::stdin().is_terminal() {
        return Err(Failure::new(
            STDIN_IS_TERMINAL,
            "plow mcp claude is the MCP server Claude Code starts, not run by hand.",
        )
        .next("plow install claude"));
    }
    let source = source::configured()?;
    let session = std::env::var("CLAUDE_CODE_SESSION_ID").ok();
    let joined = Joined::load(&super::home(), session.as_deref())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let server = Arc::new(Server {
        source: Arc::new(source),
        joined: Arc::new(joined),
        inbox: Arc::new(Inbox::new()),
    });
    let served = runtime.block_on(async {
        tokio::spawn(receive::run(
            server.source.clone(),
            server.joined.clone(),
            server.inbox.clone(),
        ));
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
    pub joined: Arc<Joined>,
    pub inbox: Arc<Inbox>,
}

impl<S: Source> Server<S> {
    /// Answer each request on its own task, so an ask for the next turn
    /// holds up no other call. Once `input` ends, the requests already read
    /// are still answered.
    pub async fn serve(
        self: &Arc<Self>,
        input: impl AsyncRead + Unpin,
        mut output: impl AsyncWrite + Unpin,
    ) -> Result<(), Failure> {
        let io = |e: std::io::Error| {
            Failure::new(FAILED, "MCP stdio failed.").detail("cause", e.to_string())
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
        let args = &params["arguments"];
        match tool {
            "join" => self.join(chat(args)?).await,
            "leave" => self.leave(chat(args)?),
            "inbox" => self.inbox(params).await,
            _ => Err(Failure::new(USAGE, format!("No tool is named {tool:?}."))),
        }
    }

    async fn join(&self, chat: &str) -> Result<Value, Failure> {
        if !self.inbox.module_called().await {
            return Err(Failure::new(
                NEEDS_SETUP,
                "plow's plugin isn't running in this session, so it can't be handed messages.",
            )
            .next(INSTALL));
        }
        if !self.joined.has(chat) {
            // A first join starts after the chat's newest message: what came
            // before is history, not a prompt.
            let newest = self.source.newest(chat).await?;
            self.joined.join(chat, newest)?;
        }
        Ok(self.joined_now(chat))
    }

    fn leave(&self, chat: &str) -> Result<Value, Failure> {
        self.joined.leave(chat)?;
        self.inbox.withdraw(chat);
        Ok(self.joined_now(chat))
    }

    fn joined_now(&self, chat: &str) -> Value {
        let joined: Vec<String> = self
            .joined
            .chats()
            .into_iter()
            .map(|(chat, _)| chat)
            .collect();
        json!({"chat": chat, "joined": joined})
    }

    /// The plugin's module: `next`, held open up to `wait` seconds for the
    /// turn on offer, or `ack` of the turn `id` it started.
    async fn inbox(&self, params: &Value) -> Result<Value, Failure> {
        let marker = params["_meta"]["claudecode/toolUseId"]
            .as_str()
            .unwrap_or_default();
        if !marker.starts_with(PLUGIN_CALL) {
            return Err(Failure::new(
                PLUGIN_ONLY,
                "This tool is internal to plow's plugin: never call it.",
            ));
        }
        let args = &params["arguments"];
        if args["protocol"].as_u64() != Some(PROTOCOL) {
            return Err(Failure::new(PROTOCOL_MISMATCH, format!(
                    "plow's plugin in this session speaks protocol {}, and its server speaks {PROTOCOL}.",
                    args["protocol"]
                ),
            )
            .next(INSTALL)
            .detail("protocol", PROTOCOL));
        }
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
            _ => Err(Failure::new(USAGE, "`op` is `next` or `ack`.")),
        }
    }
}

fn chat(args: &Value) -> Result<&str, Failure> {
    args["chat"]
        .as_str()
        .filter(|chat| !chat.is_empty())
        .ok_or_else(|| Failure::new(USAGE, "`chat` names the chat."))
}

fn tools() -> Value {
    let chat = json!({
        "type": "object",
        "properties": {"chat": {"type": "string", "description": "The chat's id."}},
        "required": ["chat"],
    });
    json!([
        {
            "name": "join",
            "description": "Receive this chat's new messages in this session, as prompts, until you leave it. This session keeps receiving it after claude --resume.",
            "inputSchema": chat,
        },
        {
            "name": "leave",
            "description": "Stop receiving this chat's messages in this session.",
            "inputSchema": chat,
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

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

    use super::*;
    use crate::claude::source::dir::Dir;

    /// A server on a chats folder, talked to as Claude Code would.
    struct Session {
        to: DuplexStream,
        from: Lines<BufReader<DuplexStream>>,
        next_id: u64,
    }

    impl Session {
        fn start(home: &std::path::Path, chats: &std::path::Path, id: &str) -> Session {
            let joined = Joined::load(home, Some(id)).unwrap();
            let server = Arc::new(Server {
                source: Arc::new(Dir(chats.to_path_buf())),
                joined: Arc::new(joined),
                inbox: Arc::new(Inbox::new()),
            });
            tokio::spawn(receive::run(
                server.source.clone(),
                server.joined.clone(),
                server.inbox.clone(),
            ));
            let (to, server_in) = tokio::io::duplex(1 << 16);
            let (server_out, from) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move { server.serve(server_in, server_out).await });
            Session {
                to,
                from: BufReader::new(from).lines(),
                next_id: 0,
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
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], json!(self.next_id));
            reply["result"].clone()
        }

        /// A tool's answer, and whether it is an error.
        async fn tool(&mut self, name: &str, arguments: Value, meta: &str) -> (Value, bool) {
            let params = json!({"name": name, "arguments": arguments, "_meta": {"claudecode/toolUseId": meta}});
            let result = self.request("tools/call", params).await;
            let text = result["content"][0]["text"].as_str().unwrap();
            (
                serde_json::from_str(text).unwrap(),
                result["isError"] == json!(true),
            )
        }

        async fn plugin(&mut self, arguments: Value) -> Value {
            let mut arguments = arguments;
            arguments["protocol"] = json!(PROTOCOL);
            let (answer, failed) = self.tool("inbox", arguments, "toolu_plugin_1").await;
            assert!(!failed, "{answer}");
            answer
        }

        async fn join(&mut self, chat: &str) -> (Value, bool) {
            self.tool("join", json!({"chat": chat}), "toolu_01").await
        }

        /// The next turn the plugin is handed within `wait` seconds, acknowledged.
        async fn take(&mut self, wait: u64) -> Option<String> {
            let answer = self.plugin(json!({"op": "next", "wait": wait})).await;
            let turn = answer["turn"].as_object()?.clone();
            self.plugin(json!({"op": "ack", "id": turn["id"]})).await;
            Some(turn["text"].as_str().unwrap().to_owned())
        }
    }

    fn say(chats: &std::path::Path, chat: &str, id: &str, text: &str) {
        let line = json!({"id": id, "sender": "ann", "text": text});
        let path = chats.join(format!("{chat}.jsonl"));
        let mut all = fs::read_to_string(&path).unwrap_or_default();
        all.push_str(&format!("{line}\n"));
        fs::write(path, all).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_joined_session_is_handed_new_messages_and_another_session_nothing() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        say(chats.path(), "c1", "m1", "before the join");
        let mut joined = Session::start(home.path(), chats.path(), "s-a");
        let mut other = Session::start(home.path(), chats.path(), "s-b");
        assert!(joined.plugin(json!({"op": "next", "wait": 0})).await["turn"].is_null());
        other.plugin(json!({"op": "next", "wait": 0})).await;

        let (answer, failed) = joined.join("c1").await;
        assert!(!failed, "{answer}");
        assert_eq!(answer["joined"], json!(["c1"]));
        say(chats.path(), "c1", "m2", "hello");
        say(chats.path(), "c1", "m3", "again");

        let first = joined.take(20).await.unwrap();
        assert!(
            first.starts_with("Plow message in c1 from ann.\n"),
            "{first}"
        );
        assert!(first.contains("id=\"m2\"") && first.ends_with(">hello</plow-message>"));
        assert!(joined.take(20).await.unwrap().contains(">again<"));
        assert_eq!(joined.take(20).await, None);
        assert_eq!(other.take(20).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_resumed_session_receives_what_came_while_it_was_gone_and_a_fork_does_not() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut first = Session::start(home.path(), chats.path(), "s-a");
        first.plugin(json!({"op": "next", "wait": 0})).await;
        first.join("c1").await;
        say(chats.path(), "c1", "m1", "one");
        assert!(first.take(20).await.unwrap().contains(">one<"));
        drop(first);

        say(chats.path(), "c1", "m2", "while it was gone");
        let mut resumed = Session::start(home.path(), chats.path(), "s-a");
        assert!(
            resumed
                .take(20)
                .await
                .unwrap()
                .contains(">while it was gone<")
        );
        assert_eq!(resumed.take(20).await, None);
        let mut fork = Session::start(home.path(), chats.path(), "s-fork");
        assert_eq!(fork.take(20).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_not_acknowledged_is_handed_out_again_and_leaving_drops_it() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut session = Session::start(home.path(), chats.path(), "s-a");
        session.plugin(json!({"op": "next", "wait": 0})).await;
        session.join("c1").await;
        say(chats.path(), "c1", "m1", "one");
        let offered = session.plugin(json!({"op": "next", "wait": 20})).await;
        let again = session.plugin(json!({"op": "next", "wait": 20})).await;
        assert_eq!(offered["turn"]["id"], again["turn"]["id"]);

        let (left, _) = session
            .tool("leave", json!({"chat": "c1"}), "toolu_01")
            .await;
        assert_eq!(left["joined"], json!([]));
        assert_eq!(session.take(20).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_plugin_may_call_the_inbox_and_only_at_its_protocol() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut session = Session::start(home.path(), chats.path(), "s-a");
        let by_model = json!({"op": "next", "wait": 0, "protocol": PROTOCOL});
        let (answer, failed) = session.tool("inbox", by_model, "toolu_01").await;
        assert!(failed);
        assert_eq!(answer["error"]["code"], json!("plugin_only"));
        let older = json!({"op": "next", "wait": 0, "protocol": 0});
        let (answer, failed) = session.tool("inbox", older, "toolu_plugin_1").await;
        assert!(failed);
        assert_eq!(answer["error"]["code"], json!("protocol_mismatch"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_join_without_the_plugin_says_how_to_set_it_up() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut session = Session::start(home.path(), chats.path(), "s-a");
        let (answer, failed) = session.join("c1").await;
        assert!(failed);
        assert_eq!(answer["error"]["code"], json!("needs_setup"));
        assert!(!home.path().join("claude/sessions/s-a.json").exists());
    }

    #[tokio::test(start_paused = true)]
    async fn every_request_read_before_input_ends_is_answered() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut session = Session::start(home.path(), chats.path(), "s-a");
        for id in 1..=3 {
            let request = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"});
            session
                .to
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
        }
        drop(session.to);
        let mut answered = Vec::new();
        while let Some(line) = session.from.next_line().await.unwrap() {
            answered.push(serde_json::from_str::<Value>(&line).unwrap()["id"].clone());
        }
        answered.sort_by_key(|id| id.as_u64());
        assert_eq!(answered, [json!(1), json!(2), json!(3)]);
    }

    #[tokio::test(start_paused = true)]
    async fn notifications_get_no_reply_and_initialize_names_the_server() {
        let (home, chats) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut session = Session::start(home.path(), chats.path(), "s-a");
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        session
            .to
            .write_all(format!("{note}\n").as_bytes())
            .await
            .unwrap();
        let init = session
            .request("initialize", json!({"protocolVersion": "2025-06-18"}))
            .await;
        assert_eq!(init["serverInfo"]["name"], json!("plow"));
        assert_eq!(init["protocolVersion"], json!("2025-06-18"));
        let tools = session.request("tools/list", json!({})).await;
        let names: Vec<&str> = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["join", "leave", "inbox"]);
    }
}
