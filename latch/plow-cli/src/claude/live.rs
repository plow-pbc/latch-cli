//! Plow chat as the receiving source: the agent's chats and their messages
//! read through Plow's API, and Plow's WebSocket ringing when to read again.
//!
//! The socket says which chat changed; only a changed chat is read, newest
//! page first, back to what was handed over. A reconnect marks every chat
//! changed, so what came while the socket was down is read too, but for
//! reactions: one added while the socket was down is never handed over.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;

use super::source::{Began, Chat, Message, Sender, Source};
use crate::api::{self, Agent, Client};
use crate::auth::Sources;
use crate::failure::{FAILED, Failure};
use crate::listen::{Event, Reaction, listen};

/// How many of a chat's messages one read takes: Plow's largest page.
const PAGE: u8 = 100;
/// How long a chat left unread (a read failed, or a cursor couldn't be
/// kept) waits before it is read again without a ring.
const AGAIN: Duration = Duration::from_secs(5);
/// How long Plow may go unheard across a reconnect before the session is
/// told it may have missed texts (Plow answers a ping every 30 seconds).
/// Tests see every reconnect.
const QUIET: jiff::SignedDuration =
    jiff::SignedDuration::from_secs(if cfg!(test) { 0 } else { 60 });

pub struct Live {
    sources: Sources,
    /// Dropped at each connect of Plow's socket, so the next call
    /// resolves the credential again, as the socket did.
    client: Mutex<Option<Arc<Client>>>,
    /// The first agent and base a credential named: this server's for life.
    first: OnceLock<(String, String)>,
    bell: Notify,
    changed: Mutex<Changed>,
    reactions: Mutex<Vec<Reaction>>,
    began: Mutex<Option<Began>>,
    /// Notified after each `Ready`, for tests to wait on.
    #[cfg(test)]
    pub ready: Arc<Notify>,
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
            reactions: Mutex::default(),
            // Due before the first delivery, ahead of any text it hands over.
            began: Mutex::new(Some(Began::Start)),
            #[cfg(test)]
            ready: Arc::default(),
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
        Ok(self.client().await?.agent().clone())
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

    async fn after(&self, chat: &str, handed: &[String]) -> Result<Vec<Message>, Failure> {
        let Some(ring) = self.changed.lock().unwrap().chats.get(chat).copied() else {
            return Ok(Vec::new());
        };
        let client = self.client().await?;
        // Newest first, page by page, back to one with a message handed
        // over, and one page more when that one ends on a message that
        // wasn't: it may have arrived late, or be older than all handed over.
        // When the chat's history no longer has any, only the newest page is
        // left.
        let known = |m: &api::Message| handed.contains(&m.uid);
        let (mut messages, mut newest, mut before) = (Vec::new(), 0, None);
        let mut found = 0;
        loop {
            let page = client.read(chat, Some(PAGE), before.as_deref()).await?;
            messages.extend(page.messages);
            if before.is_none() {
                newest = messages.len();
            }
            let had = std::mem::replace(&mut found, messages.iter().filter(|m| known(m)).count());
            let whole = found > 0 && (found == handed.len() || messages.last().is_some_and(known));
            before = page.next_before;
            if had > 0 || whole || before.is_none() {
                break;
            }
        }
        match messages.iter().rposition(known) {
            Some(oldest) => messages.truncate(oldest),
            None if !handed.is_empty() => messages.truncate(newest),
            None => {}
        }
        messages.retain(|m| !known(m));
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

    /// Each quoting the start of the message it is on, when that is among
    /// the chat's newest.
    async fn reactions(&self) -> Vec<(String, Message)> {
        let added = std::mem::take(&mut *self.reactions.lock().unwrap());
        let mut turns = Vec::new();
        for Reaction {
            event_id,
            data: added,
        } in added
        {
            let page = match self.client().await {
                Ok(client) => client.read(&added.chat_uid, Some(PAGE), None).await.ok(),
                Err(_) => None,
            };
            let on = page.and_then(|page| {
                (page.messages.into_iter()).find(|message| message.uid == added.message_uid)
            });
            let quote = on.map_or(String::new(), |on| on.body.chars().take(80).collect());
            let reaction = &added.reaction;
            let emoji = match reaction["type"].as_str().unwrap_or_default() {
                "like" => "👍",
                "love" => "❤️",
                "dislike" => "👎",
                "laugh" => "😂",
                "emphasize" => "‼️",
                "question" => "❓",
                _ => reaction["custom_emoji"].as_str().unwrap_or("?"),
            };
            let message = Message {
                uid: added.message_uid,
                chat_uid: added.chat_uid,
                direction: "inbound".into(),
                body: quote,
                sender: sender(reaction["actor"].clone()),
                sent: None,
                attachments: Vec::new(),
                reaction: Some(emoji.to_owned()),
            };
            turns.push((event_id, message));
        }
        turns
    }

    fn began(&self) -> Option<Began> {
        self.began.lock().unwrap().take()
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
            Event::Ready { heard } => {
                self.client.lock().unwrap().take();
                let at = jiff::Timestamp::now();
                if let Some(heard) = heard.filter(|heard| at.duration_since(*heard) >= QUIET) {
                    *self.began.lock().unwrap() = Some(Began::Again { at, heard });
                }
                self.ring(None);
                #[cfg(test)]
                self.ready.notify_one();
            }
            Event::Gap { .. } => {}
            Event::Reaction(added) => {
                self.reactions.lock().unwrap().push(added);
                self.bell.notify_one();
            }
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

fn sender(sender: serde_json::Value) -> Sender {
    serde_json::from_value(sender).unwrap_or(Sender {
        kind: "unknown".into(),
        role: None,
        name: None,
        line: None,
    })
}

fn message(message: api::Message) -> Message {
    Message {
        uid: message.uid,
        chat_uid: message.chat_uid,
        direction: message.direction,
        body: message.body,
        sender: sender(message.sender),
        sent: message.created_at.parse().ok(),
        attachments: message.attachments,
        reaction: None,
    }
}
