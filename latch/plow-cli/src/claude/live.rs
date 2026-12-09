//! Plow chat as the receiving source: the agent's chats and their messages
//! read through Plow's API, and Plow's WebSocket ringing when to read again.
//!
//! The socket says which chat changed; only a changed chat is read, newest
//! page first, back to its cursor. A reconnect marks every chat changed, so
//! what came while the socket was down is read too.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;

use super::source::{Agent, Chat, Message, Sender, Source};
use crate::api::{self, Client};
use crate::auth::Sources;
use crate::failure::{FAILED, Failure};
use crate::listen::{Event, listen};

/// How many of a chat's messages one read takes: Plow's largest page.
const PAGE: u8 = 100;
/// How long a chat left unread (a read failed, or a cursor couldn't be
/// kept) waits before it is read again without a ring.
const AGAIN: Duration = Duration::from_secs(5);

pub struct Live {
    sources: Sources,
    /// Dropped at each connect of Plow's socket, so the next call
    /// resolves the credential again, as the socket did.
    client: Mutex<Option<Arc<Client>>>,
    /// The first agent and base a credential named: this server's for life.
    first: OnceLock<(String, String)>,
    bell: Notify,
    changed: Mutex<Changed>,
}

/// The chats to read: each with the number of the ring that marked it, so a
/// read that raced a newer ring keeps the mark.
struct Changed {
    every: bool,
    chats: HashMap<String, u64>,
    rings: u64,
}

impl Live {
    /// Nothing is resolved yet: without a credential, each tool answers
    /// why, and the server keeps serving until one is provisioned.
    pub fn new(sources: Sources) -> Live {
        Live {
            sources,
            client: Mutex::new(None),
            first: OnceLock::new(),
            bell: Notify::new(),
            changed: Mutex::new(Changed {
                every: true,
                chats: HashMap::new(),
                rings: 0,
            }),
        }
    }

    fn ring(&self, chat: Option<String>) {
        let mut changed = self.changed.lock().unwrap();
        changed.rings += 1;
        let ring = changed.rings;
        match chat {
            Some(chat) => {
                changed.chats.insert(chat, ring);
            }
            None => changed.every = true,
        }
        drop(changed);
        self.bell.notify_one();
    }
}

impl Source for Live {
    /// Known once the agent is: before, no credential was accepted.
    fn base(&self) -> &str {
        self.first.get().map_or("", |(_, base)| base)
    }

    async fn client(&self) -> Result<Arc<Client>, Failure> {
        if let Some(client) = self.client.lock().unwrap().clone() {
            return Ok(client);
        }
        let client = Arc::new(Client::connect(&self.sources).await?);
        let named = (
            client.agent().uid.clone(),
            client.credential().api_base.clone(),
        );
        if *self.first.get_or_init(|| named.clone()) != named {
            return Err(Failure::new(
                FAILED,
                "The credential now names another agent than this session's.".into(),
            )
            .next("Restart Claude Code (/exit, then claude --resume)."));
        }
        *self.client.lock().unwrap() = Some(client.clone());
        Ok(client)
    }

    async fn agent(&self) -> Result<Agent, Failure> {
        let client = self.client().await?;
        let agent = client.agent();
        Ok(Agent {
            uid: agent.uid.clone(),
            name: agent.name.clone(),
        })
    }

    async fn chats(&self) -> Result<Vec<Chat>, Failure> {
        let chats = self.client().await?.list_chats().await?;
        let chats: Vec<Chat> = chats.into_iter().map(chat).collect();
        let mut changed = self.changed.lock().unwrap();
        if std::mem::take(&mut changed.every) {
            let ring = changed.rings;
            for chat in &chats {
                changed.chats.insert(chat.uid.clone(), ring);
            }
        }
        Ok(chats)
    }

    async fn after(&self, chat: &str, cursor: Option<&str>) -> Result<Vec<Message>, Failure> {
        let Some(ring) = self.changed.lock().unwrap().chats.get(chat).copied() else {
            return Ok(Vec::new());
        };
        let client = self.client().await?;
        // Newest first, page by page, back to the cursor. A cursor no longer
        // in the chat's history leaves only the newest page.
        let (mut messages, mut newest, mut before) = (Vec::new(), 0, None);
        loop {
            let page = client.read(chat, Some(PAGE), before.as_deref()).await?;
            let at = cursor.and_then(|cursor| page.messages.iter().position(|m| m.uid == cursor));
            messages.extend(page.messages.into_iter().take(at.unwrap_or(usize::MAX)));
            if before.is_none() {
                newest = messages.len();
            }
            match (at, page.next_before) {
                (Some(_), _) => break,
                (None, Some(next)) => before = Some(next),
                (None, None) => {
                    if cursor.is_some() {
                        messages.truncate(newest);
                    }
                    break;
                }
            }
        }
        if messages.is_empty() {
            let mut changed = self.changed.lock().unwrap();
            if changed.chats.get(chat) == Some(&ring) {
                changed.chats.remove(chat);
            }
        }
        Ok(messages.into_iter().rev().map(message).collect())
    }

    async fn newest(&self, chat: &str) -> Result<Option<String>, Failure> {
        let page = self.client().await?.read(chat, Some(1), None).await?;
        Ok(page.messages.into_iter().next().map(|message| message.uid))
    }

    async fn changed(&self) {
        let unread = !self.changed.lock().unwrap().chats.is_empty();
        match unread {
            true => {
                let _ = tokio::time::timeout(AGAIN, self.bell.notified()).await;
            }
            false => self.bell.notified().await,
        }
    }

    async fn watch(&self) {
        // Until Plow refuses the credential for good; the API calls then
        // fail the same way, and receiving waits on them.
        let _ = listen(&self.sources, Vec::new, |event| match event {
            Event::Message(message) => self.ring(Some(message.chat_uid)),
            Event::Ready => {
                self.client.lock().unwrap().take();
                self.ring(None);
            }
            Event::Gap { .. } => {}
        })
        .await;
    }
}

/// A participant Plow describes in a way this build doesn't know is `Other`.
fn chat(chat: api::Chat) -> Chat {
    let participants = (chat.participants.into_iter())
        .map(|p| serde_json::from_value(p).unwrap_or(super::source::Participant::Other))
        .collect();
    Chat {
        uid: chat.uid,
        trusted: chat.trusted,
        participants,
    }
}

fn message(message: api::Message) -> Message {
    let sender = serde_json::from_value(message.sender).unwrap_or(Sender {
        kind: "unknown".into(),
        role: None,
        name: None,
    });
    Message {
        uid: message.uid,
        chat_uid: message.chat_uid,
        direction: message.direction,
        body: message.body,
        sender,
        attachments: message.attachments,
    }
}
