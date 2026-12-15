//! Plow chat as the receiving source: the agent's chats and their messages
//! read through Plow's API, and Plow's WebSocket ringing when to read again.
//!
//! The socket says which chat changed; only a changed chat is read, newest
//! page first, back to what the agent had. Each connect marks every chat
//! changed, so what came while the socket was down is read too, but for
//! reactions: one added while the socket was down is never handed over.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;

use super::source::{Agent, Chat, Mark, Message, Sender, Source, Unread};
use crate::api::{self, Client};
use crate::auth::Sources;
use crate::failure::{FAILED, Failure};
use crate::listen::{Event, Reaction, listen};

/// How many of a chat's messages one read takes: Plow's largest page.
const PAGE: u8 = 100;
/// How long a chat left unread (a read failed, or had messages) waits
/// before it is read again without a ring.
const AGAIN: Duration = Duration::from_secs(5);
/// How long after a connect every chat is read once more: Plow says
/// `connected` just before the socket gets events, so one between is in
/// neither the first read nor the socket.
const SETTLED: Duration = Duration::from_secs(5);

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
    /// The messages the socket brought.
    heard: Mutex<HashSet<String>>,
}

/// The chats to read: each with the number of the ring that marked it, so a
/// read that raced a newer ring keeps the mark.
struct Changed {
    every: bool,
    /// Set with `every` by a connect, until asked.
    sweep: bool,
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
                sweep: true,
                chats: HashMap::new(),
                rings: 0,
            }),
            reactions: Mutex::default(),
            heard: Mutex::default(),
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
            None => (changed.every, changed.sweep) = (true, true),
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
            created_at: agent.created_at,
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

    async fn unread(&self, chat: &str, mark: &Mark) -> Result<Option<Unread>, Failure> {
        let Some(ring) = self.changed.lock().unwrap().chats.get(chat).copied() else {
            return Ok(None);
        };
        let client = self.client().await?;
        let (mut messages, mut newest, mut before) = (Vec::new(), None, None);
        loop {
            let page = client.read(chat, Some(PAGE), before.as_deref()).await?;
            let read: Vec<Message> = page.messages.into_iter().map(message).collect();
            let reached = mark.reached(&read);
            messages.extend(read);
            newest.get_or_insert(messages.len());
            before = page.next_before;
            if reached || before.is_none() {
                break;
            }
        }
        let unread = mark.unread(messages, newest.unwrap_or_default());
        if unread.messages.is_empty() {
            let mut changed = self.changed.lock().unwrap();
            if changed.chats.get(chat) == Some(&ring) {
                changed.chats.remove(chat);
            }
        }
        Ok(Some(unread))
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
                created_at: None,
                mentions: None,
                attachments: Vec::new(),
                reaction: Some(emoji.to_owned()),
            };
            turns.push((event_id, message));
        }
        turns
    }

    fn sweeping(&self) -> bool {
        std::mem::take(&mut self.changed.lock().unwrap().sweep)
    }

    fn heard(&self, uid: &str) -> bool {
        self.heard.lock().unwrap().contains(uid)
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
        let connected = Notify::new();
        let settled = async {
            loop {
                connected.notified().await;
                tokio::time::sleep(SETTLED).await;
                self.ring(None);
            }
        };
        // Until Plow refuses the credential for good; the API calls then
        // fail the same way, and receiving waits on them.
        let receiving = listen(&self.sources, Vec::new, |event| match event {
            Event::Message(message) => {
                self.heard.lock().unwrap().insert(message.uid);
                self.ring(Some(message.chat_uid));
            }
            Event::Ready => {
                self.client.lock().unwrap().take();
                self.ring(None);
                connected.notify_one();
            }
            Event::Gap { .. } => {}
            Event::Reaction(added) => {
                self.reactions.lock().unwrap().push(added);
                self.bell.notify_one();
            }
        });
        tokio::select! {
            _ = receiving => {}
            () = settled => {}
        }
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
        created_at: message.created_at.parse().ok(),
        mentions: message.mentions,
        attachments: message.attachments,
        reaction: None,
    }
}
