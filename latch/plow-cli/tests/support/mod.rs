//! A stub Plow on a loopback port: the chat routes plow calls, with one chat
//! `cht_1`, and the WebSocket. It records every request, and a test can
//! make any route answer something else, add messages, push them live, or
//! drop every open socket.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_websockets::{Message, ServerBuilder};

pub const AGENT: &str = "agt_1";
pub const LINE: &str = "ln_1";
pub const CHAT: &str = "cht_1";

/// A request as the stub received it.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// Below the base's own path, query included: `/v1/chats`.
    pub path: String,
    pub authorization: Option<String>,
    pub body: Value,
    /// The body's bytes, as sent.
    pub raw: Vec<u8>,
}

#[derive(Clone)]
enum Push {
    Frame(String),
    Drop,
}

#[derive(Default)]
struct State {
    requests: Vec<Request>,
    /// `cht_1`'s messages, oldest first.
    messages: Vec<Value>,
    /// (method, path prefix, status, body): answered before any route.
    answers: Vec<(String, String, u16, Value)>,
    tickets: usize,
    /// While set, a new socket waits before Plow's `connected` frame.
    hold_connected: bool,
    /// The stub's own base, for the upload URLs it gives.
    base: String,
    /// Each declared attachment, uploaded or not.
    attachments: Vec<Value>,
    /// Each file sent in `cht_1`, by attachment uid: its bytes.
    files: Vec<(String, Vec<u8>)>,
    /// `cht_1`'s trust and participants, once a test sets them.
    chat: Option<(bool, Value)>,
    /// A second chat, listed first.
    another: Option<String>,
    /// Whether the links Plow gave before `expire_links` have expired.
    expired: bool,
}

pub struct Stub {
    /// The base to give plow: `http://127.0.0.1:PORT` and the prefix.
    pub base: String,
    state: Arc<Mutex<State>>,
    push: broadcast::Sender<Push>,
}

impl Stub {
    /// A stub serving under `prefix` (`""`, or a path such as `/plow`).
    pub fn start(prefix: &str) -> Stub {
        let (push, _) = broadcast::channel(64);
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}{prefix}", std_listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            base: base.clone(),
            ..State::default()
        }));
        let (serving, prefix) = ((state.clone(), push.clone()), prefix.to_string());
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = TcpListener::from_std(std_listener).unwrap();
                loop {
                    let (stream, _) = listener.accept().await.unwrap();
                    let (state, push) = serving.clone();
                    tokio::spawn(serve(stream, prefix.clone(), state, push));
                }
            });
        });
        Stub { base, state, push }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.state.lock().unwrap().requests.clone()
    }

    /// Makes `method` on any path starting `path` answer `status` and `body`.
    pub fn answer(&self, method: &str, path: &str, status: u16, body: Value) {
        let answer = (method.into(), path.into(), status, body);
        self.state.lock().unwrap().answers.insert(0, answer);
    }

    /// Adds an inbound message from the owner to `cht_1`'s history.
    pub fn inbound(&self, body: &str) -> Value {
        let mut state = self.state.lock().unwrap();
        let sender = json!({"type": "member", "role": "owner", "display_name": "Pat"});
        let message = message(state.messages.len() + 1, "inbound", body, sender);
        state.messages.push(message.clone());
        message
    }

    /// Adds a message sent `at` (a whole second) to `cht_1`'s history where
    /// Plow lists it: by when it was sent, however late it was stored.
    pub fn sent(&self, direction: &str, body: &str, at: jiff::Timestamp) -> Value {
        let mut state = self.state.lock().unwrap();
        let sender = json!({"type": "member", "role": "owner", "display_name": "Pat"});
        let mut message = message(state.messages.len() + 1, direction, body, sender);
        message["created_at"] = json!(at.to_string());
        let sent = |m: &Value| m["created_at"].as_str().unwrap().to_owned();
        let place = (state.messages.iter()).position(|m| sent(m) > sent(&message));
        let place = place.unwrap_or(state.messages.len());
        state.messages.insert(place, message.clone());
        message
    }

    /// Makes the agent one Plow made at `created_at`.
    pub fn made(&self, created_at: &str) {
        let agent = json!({"uid": AGENT, "name": "Aspen", "created_at": created_at});
        let me = json!({"agent": agent, "line": {"uid": LINE}, "chats": []});
        self.answer("GET", "/v1/agents/me", 200, me);
    }

    /// Lists `chat` before `cht_1`; `answer` gives its messages.
    pub fn another_chat(&self, chat: &str) {
        self.state.lock().unwrap().another = Some(chat.into());
    }

    /// Adds an inbound message from the owner to `cht_1`'s history with a
    /// file, `name` holding `bytes`, linked as Plow links it: a signed path
    /// below the API's base.
    pub fn inbound_file(&self, name: Option<&str>, bytes: &[u8]) -> Value {
        let mut state = self.state.lock().unwrap();
        let uid = format!("att_{}", state.files.len() + 1);
        state.files.push((uid.clone(), bytes.to_vec()));
        let sender = json!({"type": "member", "role": "owner", "display_name": "Pat"});
        let mut message = message(state.messages.len() + 1, "inbound", "", sender);
        message["attachments"] = json!([{
            "uid": uid, "filename": name, "content_type": "image/jpeg", "size_bytes": bytes.len(),
            "status": "received", "part_index": 0,
            "url": format!("/v1/chats/{CHAT}/attachments/{uid}/content?exp=1&sig=s"),
            "url_expires_at": "2026-12-07T12:05:00Z",
        }]);
        state.messages.push(message.clone());
        message
    }

    /// Expires every file link given so far, as five minutes do; the
    /// history links each file afresh.
    pub fn expire_links(&self) {
        let mut state = self.state.lock().unwrap();
        state.expired = true;
        for message in &mut state.messages {
            for attachment in message["attachments"].as_array_mut().into_iter().flatten() {
                let link = attachment["url"]
                    .as_str()
                    .map(|url| url.replace("sig=s", "sig=s2"));
                attachment["url"] = link.into();
            }
        }
    }

    /// Makes `cht_1` `trusted` (or not), with these `participants`.
    pub fn chat(&self, trusted: bool, participants: Value) {
        self.state.lock().unwrap().chat = Some((trusted, participants));
    }

    /// Sends `message` to every open socket as Plow's `message_received`.
    pub fn push(&self, message: &Value) {
        let event = json!({
            "event_id": "evt_1",
            "event_type": "message_received",
            "created_at": "2026-12-07T12:00:00Z",
            "chat_id": message["chat_uid"],
            "data": {"type": "message_received", "message": message, "participants": []},
        });
        self.frame(&event);
    }

    /// Sends `event` to every open socket.
    pub fn frame(&self, event: &Value) {
        let _ = self.push.send(Push::Frame(event.to_string()));
    }

    /// Makes new sockets wait before `connected`, as Plow does while it
    /// records the socket's presence; until `hold_connected(false)`.
    pub fn hold_connected(&self, hold: bool) {
        self.state.lock().unwrap().hold_connected = hold;
    }

    /// Closes every open socket, as a dropped connection would.
    pub fn drop_sockets(&self) {
        let _ = self.push.send(Push::Drop);
    }
}

fn message(n: usize, direction: &str, body: &str, sender: Value) -> Value {
    json!({
        "uid": format!("msg_{n}"),
        "object": "message",
        "chat_uid": CHAT,
        "direction": direction,
        "body": body,
        "mentions": null,
        "effect": null,
        "status": "received",
        "sender": sender,
        "reactions": [],
        "attachments": [],
        "created_at": format!("2026-12-07T12:00:{n:02}Z"),
    })
}

async fn serve(
    mut stream: TcpStream,
    prefix: String,
    state: Arc<Mutex<State>>,
    push: broadcast::Sender<Push>,
) {
    let mut peek = [0u8; 256];
    let n = stream.peek(&mut peek).await.unwrap_or(0);
    if String::from_utf8_lossy(&peek[..n]).starts_with(&format!("GET {prefix}/v1/ws?")) {
        return socket(stream, &prefix, state, push.subscribe()).await;
    }
    let Some(request) = read_request(&mut stream, &prefix).await else {
        return;
    };
    let file = file(&state.lock().unwrap(), &request);
    let (status, body) = match file {
        Some(bytes) => (200, bytes),
        None => {
            let (status, body) = route(&mut state.lock().unwrap(), &request);
            (status, body.to_string().into_bytes())
        }
    };
    state.lock().unwrap().requests.push(request);
    let head = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&[head.into_bytes(), body].concat()).await;
}

async fn read_request(stream: &mut TcpStream, prefix: &str) -> Option<Request> {
    let mut bytes = Vec::new();
    let head_end = loop {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let header = |name: &str| {
        (head.lines())
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            })
            .map(|(_, value)| value.trim().to_string())
    };
    let length: usize = header("content-length").map_or(0, |n| n.parse().unwrap());
    while bytes.len() < head_end + length {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.ok()?;
        bytes.extend_from_slice(&chunk[..n]);
    }
    Some(Request {
        method,
        path: path.strip_prefix(prefix)?.to_string(),
        authorization: header("authorization"),
        body: serde_json::from_slice(&bytes[head_end..]).unwrap_or(Value::Null),
        raw: bytes[head_end..].to_vec(),
    })
}

/// A file's bytes, for a signed link to one the stub holds; Plow's own
/// answers come first, as for any route.
fn file(state: &State, request: &Request) -> Option<Vec<u8>> {
    let answered = (state.answers.iter())
        .any(|(m, prefix, _, _)| *m == request.method && request.path.starts_with(prefix.as_str()));
    let (path, query) = request.path.split_once('?')?;
    let uid = path
        .strip_prefix(&format!("/v1/chats/{CHAT}/attachments/"))?
        .strip_suffix("/content")?;
    let signed = query.ends_with(if state.expired { "sig=s2" } else { "sig=s" });
    let bytes = state.files.iter().find(|(known, _)| known == uid);
    (request.method == "GET" && signed && !answered)
        .then(|| bytes.map(|(_, bytes)| bytes.clone()))
        .flatten()
}

fn route(state: &mut State, request: &Request) -> (u16, Value) {
    let (method, path) = (request.method.as_str(), request.path.as_str());
    if let Some((_, _, status, body)) = (state.answers.iter())
        .find(|(m, prefix, _, _)| m == method && path.starts_with(prefix.as_str()))
    {
        return (*status, body.clone());
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let param = |name: &str| {
        (query.split('&'))
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .map(str::to_string)
    };
    let messages = format!("/v1/chats/{CHAT}/messages");
    let typing = format!("/v1/chats/{CHAT}/typing");
    match (method, path) {
        ("GET", "/v1/agents/me") => (
            200,
            json!({"agent": {"uid": AGENT, "name": "Aspen"}, "line": {"uid": LINE}, "chats": []}),
        ),
        ("GET", "/v1/chats") => {
            let (trusted, participants) = state.chat.clone().unwrap_or_else(|| {
                let owner = json!({"type": "member", "role": "owner", "display_name": "Pat"});
                (false, json!([owner]))
            });
            let chats: Vec<Value> = (state.another.as_deref().into_iter().chain([CHAT]))
                .map(|uid| {
                    json!({
                        "uid": uid, "object": "chat", "status": "active", "trusted": trusted,
                        "participants": participants, "created_at": "2026-12-07T12:00:00Z",
                    })
                })
                .collect();
            (
                200,
                json!({"object": "list", "data": chats, "has_more": false, "url": "/v1/chats"}),
            )
        }
        ("GET", path) if path == messages => {
            let limit: usize = param("limit").map_or(20, |n| n.parse().unwrap());
            let mut newest_first: Vec<Value> = state.messages.iter().rev().cloned().collect();
            if let Some(after) = param("starting_after") {
                let at = newest_first.iter().position(|m| m["uid"] == after.as_str());
                newest_first.drain(..at.map_or(newest_first.len(), |at| at + 1));
            }
            let has_more = newest_first.len() > limit;
            newest_first.truncate(limit);
            // Plow's default representation is iMessage markdown, which
            // escapes what iMessage would read as decoration; the literal
            // text comes only under `format=text_decorations`.
            for message in &mut newest_first {
                match param("format").as_deref() {
                    Some("text_decorations") => message["text_decorations"] = Value::Null,
                    _ => {
                        let body = message["body"].as_str().unwrap_or_default();
                        message["body"] = body.replace('_', "\\_").into();
                    }
                }
            }
            (
                200,
                json!({"object": "list", "data": newest_first, "has_more": has_more, "url": messages}),
            )
        }
        ("POST", path) if path == messages => {
            let body = request.body["body"].as_str().unwrap_or_default();
            // Plow reads a body as markdown unless told `none`: `_a_` is
            // italics, sent without its underscores.
            let body = match request.body["format"].as_str() {
                Some("none") => body.to_string(),
                _ => body.replace('_', ""),
            };
            let body = body.as_str();
            let last = state
                .messages
                .iter()
                .rev()
                .find(|m| m["direction"] == "outbound");
            if let Some(last) = last.filter(|last| last["body"] == body) {
                let mut held = last.clone();
                held["held"] = true.into();
                held["reason"] = "repeated_agent_message".into();
                return (200, held);
            }
            let sender = json!({"type": "agent", "relationship": "self", "line": {"uid": LINE}});
            let mut sent = message(state.messages.len() + 1, "outbound", body, sender);
            let uids = request.body["attachment_uids"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for uid in uids {
                let Some(attachment) = state.attachments.iter().find(|a| a["uid"] == uid) else {
                    return (400, json!({"error": {"message": "unknown attachment"}}));
                };
                if attachment["uploaded"] != true {
                    return (
                        409,
                        json!({"error": {"message": "attachment not uploaded"}}),
                    );
                }
                let mut attachment = attachment.clone();
                attachment.as_object_mut().unwrap().remove("uploaded");
                sent["attachments"].as_array_mut().unwrap().push(attachment);
            }
            state.messages.push(sent.clone());
            // The answer is the markdown representation, escaped.
            let mut echo = sent;
            echo["body"] = body.replace('_', "\\_").into();
            (201, echo)
        }
        ("POST", path) if path == typing => (200, json!({"ok": true})),
        ("POST", path) if path == format!("/v1/chats/{CHAT}/attachments") => {
            let uid = format!("att_{}", state.attachments.len() + 1);
            let mut attachment = request.body.clone();
            attachment["uid"] = uid.clone().into();
            attachment["uploaded"] = false.into();
            state.attachments.push(attachment);
            (
                201,
                json!({"uid": uid, "object": "attachment",
                    "upload_url": format!("{}/upload/{uid}?sig=1", state.base),
                    "upload_headers": {"content-type": request.body["content_type"]},
                    "upload_expires_at": "2026-12-07T12:05:00Z"}),
            )
        }
        ("PUT", path) if path.starts_with("/upload/") => {
            let uid = path.trim_start_matches("/upload/");
            let Some(attachment) = state.attachments.iter_mut().find(|a| a["uid"] == uid) else {
                return (404, json!({}));
            };
            if request.raw.len() as u64 != attachment["size_bytes"].as_u64().unwrap() {
                return (400, json!({}));
            }
            attachment["uploaded"] = true.into();
            (200, json!({}))
        }
        ("POST", path) if path.starts_with(&messages) && path.ends_with("/reactions") => {
            let uid = path[messages.len()..]
                .trim_matches('/')
                .trim_end_matches("/reactions");
            let Some(message) = state.messages.iter_mut().find(|m| m["uid"] == uid) else {
                let error = json!({"code": "message_not_found", "message": format!("message '{uid}' not found.")});
                return (404, json!({ "error": error }));
            };
            // The agent's own reaction is the one without a member actor.
            let reactions = message["reactions"].as_array_mut().unwrap();
            reactions.retain(|r| r["actor"]["type"] != "agent");
            if request.body["operation"] == "add" {
                reactions.push(json!({"uid": "rct_1", "object": "reaction",
                    "type": request.body["type"], "custom_emoji": request.body.get("custom_emoji"),
                    "part_index": 0, "actor": {"type": "agent", "relationship": "self"},
                    "reacted_at": "2026-12-07T12:01:00Z"}));
            }
            (200, message.clone())
        }
        ("POST", "/v1/chats") => (
            201,
            json!({
                "uid": "cht_new", "object": "chat", "status": "active",
                "trusted": request.body["trusted"], "participants": [],
                "created_at": "2026-12-07T12:00:00Z", "created": true,
            }),
        ),
        // Plow's own check: no body is a 422.
        ("POST", "/v1/ws/ticket") if request.body == json!({}) => {
            state.tickets += 1;
            let ticket = format!("tkt_{}", state.tickets);
            (
                201,
                json!({"object": "ws_ticket", "ticket": ticket, "expires_at": "2026-12-07T12:01:00Z"}),
            )
        }
        ("POST", "/v1/ws/ticket") => (422, json!({"detail": [{"msg": "Field required"}]})),
        _ => (
            404,
            json!({"error": {"code": "chat_not_found", "message": "chat not found"}}),
        ),
    }
}

async fn socket(
    stream: TcpStream,
    prefix: &str,
    state: Arc<Mutex<State>>,
    mut push: broadcast::Receiver<Push>,
) {
    let Ok((request, mut socket)) = ServerBuilder::new().accept(stream).await else {
        return;
    };
    let path = request.uri().to_string();
    state.lock().unwrap().requests.push(Request {
        method: "GET".into(),
        path: path.strip_prefix(prefix).unwrap_or(&path).to_string(),
        authorization: (request.headers().get("authorization"))
            .map(|value| value.to_str().unwrap().to_string()),
        body: Value::Null,
        raw: Vec::new(),
    });
    while state.lock().unwrap().hold_connected {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let connected = json!({"type": "connected"}).to_string();
    if socket.send(Message::text(connected)).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            pushed = push.recv() => match pushed {
                Ok(Push::Frame(text)) => {
                    if socket.send(Message::text(text)).await.is_err() {
                        return;
                    }
                }
                _ => return,
            },
            frame = socket.next() => if !matches!(frame, Some(Ok(_))) {
                return;
            },
        }
    }
}
