//! Receiving: Plow's WebSocket for every chat the agent's credential holds,
//! as hermes does it. Each connect mints a one-use ticket, opens
//! `/v1/ws?ticket=…` at the credential's base over HTTP/1.1, and then reads
//! each watched chat's history once, so what arrived while the socket was
//! down is not lost. A message is passed on once, however often it is seen.

use std::collections::HashSet;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use tokio_websockets::{ClientBuilder, Connector};

use crate::api::{Client, Kind, Message, call};
use crate::auth::Sources;
use crate::failure::{Failure, code};

/// How long a dropped socket waits before connecting again. Plow tells the
/// owner an agent is down after five minutes without one.
const RECONNECT: Duration = Duration::from_secs(5);
/// How often the socket is pinged; one with no frame since the last ping is
/// dead, and is replaced.
const PING: Duration = Duration::from_secs(30);
/// How far back a reconnect reads each chat: Plow's largest page.
const HISTORY: u8 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Connected, with each watched chat's history read; again after every
    /// reconnect, with when an earlier connection last heard from Plow.
    Ready { heard: Option<jiff::Timestamp> },
    /// A message in any of the agent's chats, the agent's own sends too.
    Message(Message),
    /// The chat's cursor is not in its newest history: what came between
    /// cannot be recovered here.
    Gap { chat_uid: String },
    /// Someone put a reaction on a message; not read back on reconnect.
    Reaction(Reaction),
}

/// Plow's `reaction_added`, its own event: a reaction replaced keeps its
/// uid, but comes in a new event.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Reaction {
    pub event_id: String,
    pub data: Added,
}

/// Who reacted with what, to which message.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Added {
    pub chat_uid: String,
    pub message_uid: String,
    pub reaction: serde_json::Value,
}

/// Receives until a failure no reconnect fixes (the credential refused or
/// gone, or now another agent's), which it returns.
///
/// `cursors` is asked on each connect for the chats to read back, each
/// with the uid of the last message its reader has: every newer one is
/// passed on, oldest first. Live messages come for every chat.
pub async fn listen(
    sources: &Sources,
    mut cursors: impl FnMut() -> Vec<(String, String)>,
    mut on: impl FnMut(Event),
) -> Failure {
    let mut agent: Option<String> = None;
    let mut seen = Seen::default();
    loop {
        let session = connected(sources, &mut agent, &mut cursors, &mut on, &mut seen);
        match session.await {
            // A failure that is not the operation's own (exit 1) is the
            // setup's or Plow's refusal: reconnecting changes nothing.
            Err(failure) if failure.code.exit != 1 => return failure,
            _ => tokio::time::sleep(RECONNECT).await,
        }
    }
}

/// One connection, until it drops.
async fn connected(
    sources: &Sources,
    agent: &mut Option<String>,
    cursors: &mut impl FnMut() -> Vec<(String, String)>,
    on: &mut impl FnMut(Event),
    seen: &mut Seen,
) -> Result<(), Failure> {
    let client = Client::connect(sources).await?;
    let uid = &client.agent().uid;
    match agent {
        Some(agent) if agent != uid => {
            let message = format!("the credential is now agent {uid}'s, not {agent}'s");
            return Err(Failure::new(code::not_configured, message));
        }
        _ => *agent = Some(uid.clone()),
    }
    #[derive(Deserialize)]
    struct Ticket {
        ticket: String,
    }
    let request = client.request(Method::POST, "/ws/ticket").json(&json!({}));
    let ticket: Ticket = call(request, Kind::Read, code::failed).await?;
    let url = socket_url(&client.credential().api_base, &ticket.ticket);
    let unreachable = |err: tokio_websockets::Error| {
        let message = format!("cannot open Plow's WebSocket: {err}");
        Failure::new(code::plow_unreachable, message)
    };
    let builder = ClientBuilder::new()
        .uri(&url)
        .map_err(|err| Failure::new(code::not_configured, format!("bad Plow API base: {err}")))?;
    let tls = tls().map_err(unreachable)?;
    let (mut socket, _) = (builder.connector(&tls).connect().await).map_err(unreachable)?;
    // Plow's first frame, sent once the socket is nearly registered: history
    // read before it could miss a message the socket also misses.
    loop {
        match socket.next().await {
            Some(Ok(frame)) if frame.as_text().is_some_and(connected_frame) => break,
            Some(Ok(_)) => {}
            Some(Err(err)) => return Err(unreachable(err)),
            None => return Ok(()),
        }
    }

    for (chat, cursor) in cursors() {
        let page = match client.read(&chat, Some(HISTORY), None).await {
            Ok(page) => page.messages,
            // Gone, or no longer this agent's: nothing to recover.
            Err(failure) if failure.code == code::no_such_chat => Vec::new(),
            Err(failure) => return Err(failure),
        };
        match page.iter().position(|message| message.uid == cursor) {
            Some(at) => {
                (page.into_iter().take(at).rev()).for_each(|message| seen.pass(message, on))
            }
            None => on(Event::Gap { chat_uid: chat }),
        }
    }
    on(Event::Ready { heard: seen.heard });
    seen.heard = Some(jiff::Timestamp::now());

    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    let mut heard = true;
    loop {
        tokio::select! {
            frame = socket.next() => match frame {
                None => return Ok(()),
                Some(Err(err)) => return Err(unreachable(err)),
                Some(Ok(frame)) => {
                    heard = true;
                    seen.heard = Some(jiff::Timestamp::now());
                    match frame.as_text().and_then(|text| serde_json::from_str(text).ok()) {
                        Some(Frame::MessageReceived { data }) => seen.pass(data.message, on),
                        Some(Frame::ReactionAdded(added)) => on(Event::Reaction(added)),
                        None => {}
                    }
                }
            },
            _ = ping.tick() => {
                if !heard {
                    return Ok(());
                }
                heard = false;
                let sent = socket.send(tokio_websockets::Message::ping("")).await;
                sent.map_err(unreachable)?;
            }
        }
    }
}

fn connected_frame(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|frame| frame["type"] == "connected")
}

/// The events passed on; any other frame is none.
#[derive(Deserialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
enum Frame {
    MessageReceived { data: Received },
    ReactionAdded(Reaction),
}

#[derive(Deserialize)]
struct Received {
    message: Message,
}

/// The socket for `ticket` at `base`, its path kept.
fn socket_url(base: &str, ticket: &str) -> String {
    let base = match base.strip_prefix("http") {
        Some(rest) => format!("ws{rest}"),
        None => base.to_string(),
    };
    format!("{base}/v1/ws?ticket={ticket}")
}

/// TLS with AWS-LC and the system's roots, offering no ALPN, so the
/// upgrade is HTTP/1.1 (the VM's proxy answers an HTTP/2 one with 404).
fn tls() -> Result<Connector, tokio_websockets::Error> {
    // An error only says one is installed already, which is as good.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    Connector::new()
}

/// The uids already passed on, and when Plow was last heard from.
#[derive(Default)]
struct Seen {
    uids: HashSet<String>,
    heard: Option<jiff::Timestamp>,
}

impl Seen {
    fn pass(&mut self, message: Message, on: &mut impl FnMut(Event)) {
        if self.uids.insert(message.uid.clone()) {
            on(Event::Message(message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_is_at_the_base_with_its_path_and_scheme() {
        let url = socket_url("https://plow-x.int.exe.xyz/plow", "tkt");
        assert_eq!(url, "wss://plow-x.int.exe.xyz/plow/v1/ws?ticket=tkt");
        assert_eq!(
            socket_url("http://127.0.0.1:9", "t"),
            "ws://127.0.0.1:9/v1/ws?ticket=t"
        );
    }

    #[test]
    fn tls_loads_with_aws_lc_and_the_system_roots() {
        assert!(matches!(tls(), Ok(Connector::Rustls(_))));
    }
}
