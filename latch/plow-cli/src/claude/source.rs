//! Where the agent's chats and their messages come from: Plow chat (see
//! `live`), or, in builds with the `test-source` feature, local files.

use jiff::Timestamp;
use serde::Deserialize;

use crate::api::Client;
use crate::failure::Failure;

/// The agent whose chats these are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub uid: String,
    pub name: String,
    /// When Plow made it, if known.
    pub created_at: Option<Timestamp>,
}

/// Plow's message record, as much of it as delivery reads.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Message {
    pub uid: String,
    pub chat_uid: String,
    /// `inbound` or `outbound`.
    pub direction: String,
    pub body: String,
    pub sender: Sender,
    /// When it was sent, not when Plow stored it.
    #[serde(default)]
    pub created_at: Option<Timestamp>,
    /// Plow's `mentions`: each tag in it, `is_me` when it is this agent's
    /// line; none when Plow doesn't know who it tags.
    #[serde(default)]
    pub mentions: Option<Vec<serde_json::Value>>,
    /// Plow's record of each file on the message.
    #[serde(default)]
    pub attachments: Vec<serde_json::Value>,
    /// On a reaction's turn, the emoji put on this message.
    #[serde(skip)]
    pub reaction: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Sender {
    /// `member`, `agent` or `system`.
    #[serde(rename = "type")]
    pub kind: String,
    /// A member's role in the chat, such as `owner`.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, alias = "display_name")]
    pub name: Option<String>,
    /// An agent's line, which names it.
    #[serde(default)]
    pub line: Option<Line>,
}

/// A chat of the agent, as much of it as delivery reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub uid: String,
    /// The chat's trusted setting in Plow.
    pub trusted: bool,
    pub participants: Vec<Participant>,
}

/// Who is in a chat: the people, and the agents of lines seated in it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Participant {
    Member {
        #[serde(default)]
        display_name: Option<String>,
        /// `owner` or `member`.
        #[serde(default)]
        role: Option<String>,
    },
    Agent {
        /// `self` for this agent, `peer` for another.
        #[serde(default)]
        relationship: Option<String>,
        #[serde(default)]
        line: Option<Line>,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Line {
    /// The persona name of the agent on the line.
    #[serde(default)]
    pub display_name: Option<String>,
}

impl Chat {
    /// A group: more than one person, or another agent besides this one.
    pub fn is_group(&self) -> bool {
        let people = (self.participants.iter())
            .filter(|p| matches!(p, Participant::Member { .. }))
            .count();
        let peer = self.participants.iter().any(|p| {
            matches!(p, Participant::Agent { relationship, .. } if relationship.as_deref() != Some("self"))
        });
        people > 1 || peer
    }
}

/// Which of a chat's messages the agent already had.
pub struct Mark {
    /// The uids of those last handed over or taken as history.
    pub seen: Vec<String>,
    pub history: History,
}

/// Which messages of a chat are history, never handed over.
#[derive(PartialEq, Eq)]
pub enum History {
    /// The chat was read before: they are among `seen`.
    Known,
    /// The message with this uid, and every older one.
    Through(String),
    /// Those sent before this.
    Before(Timestamp),
}

/// A chat's messages as a read found them, oldest first.
pub struct Unread {
    /// The uids of its history, when the mark didn't know them yet.
    pub history: Vec<String>,
    pub messages: Vec<Message>,
    /// Every message read past the history, newest first.
    pub listed: Vec<Listed>,
}

/// A message's place in its chat.
pub struct Listed {
    pub uid: String,
    pub outbound: bool,
    /// Already handed over, or history.
    pub seen: bool,
}

impl Mark {
    fn ends_at(&self, message: &Message) -> bool {
        match &self.history {
            History::Known => false,
            History::Through(last) => message.uid == *last,
            History::Before(since) => message.created_at.is_some_and(|at| at < *since),
        }
    }

    /// Whether `page`, newest first, reaches back to what the agent had, so
    /// no older page is needed.
    pub fn reached(&self, page: &[Message]) -> bool {
        (page.iter()).any(|message| self.seen.contains(&message.uid) || self.ends_at(message))
    }

    /// What is unread of `messages`, newest first and whole pages, the
    /// newest of them `page` long. A message is dated when it was sent, so
    /// one Plow stored late can be older than one the agent had.
    pub fn unread(&self, mut messages: Vec<Message>, page: usize) -> Unread {
        let at = messages.iter().position(|message| self.ends_at(message));
        let history = messages.split_off(match (at, &self.history) {
            (Some(at), _) => at,
            // Its last message is gone: only the newest page is new.
            (None, History::Through(_)) => page,
            (None, _) => messages.len(),
        });
        let listed = (messages.iter())
            .map(|message| Listed {
                uid: message.uid.clone(),
                outbound: message.direction == "outbound",
                seen: self.seen.contains(&message.uid),
            })
            .collect();
        messages.retain(|message| !self.seen.contains(&message.uid));
        messages.reverse();
        Unread {
            history: history.into_iter().rev().map(|m| m.uid).collect(),
            messages,
            listed,
        }
    }
}

pub trait Source: Send + Sync + 'static {
    /// The API base the agent is reached through, part of what receiving is
    /// kept under.
    fn base(&self) -> &str;

    fn agent(&self) -> impl Future<Output = Result<Agent, Failure>> + Send;

    /// The agent's chats.
    fn chats(&self) -> impl Future<Output = Result<Vec<Chat>, Failure>> + Send;

    /// The chat's messages the agent, with `mark`, hasn't had; none when
    /// nothing may have changed there since it was last read.
    fn unread(
        &self,
        chat: &str,
        mark: &Mark,
    ) -> impl Future<Output = Result<Option<Unread>, Failure>> + Send;

    /// Whether what is read next is read because the source connected,
    /// since last asked: what it finds came while nothing received.
    fn sweeping(&self) -> bool;

    /// Whether the message `uid` came live, as it arrived.
    fn heard(&self, _uid: &str) -> bool {
        false
    }

    /// The reactions added since last asked: Plow's event id for each, and
    /// the message it is on, sender as who reacted. None is remembered.
    fn reactions(&self) -> impl Future<Output = Vec<(String, Message)>> + Send {
        async { Vec::new() }
    }

    /// Returns once something new may have arrived.
    fn changed(&self) -> impl Future<Output = ()> + Send;

    /// Watches for what arrives, so `changed` hears of it; runs while this
    /// server receives.
    fn watch(&self) -> impl Future<Output = ()> + Send;

    /// The Plow chat client the chat tools use.
    fn client(&self) -> impl Future<Output = Result<std::sync::Arc<Client>, Failure>> + Send;
}

/// The source `plow mcp claude` uses in this build: the chats folder
/// `PLOW_CHAT_SOURCE=dir:PATH` names.
#[cfg(feature = "test-source")]
pub fn configured() -> Result<dir::Dir, Failure> {
    let set = std::env::var("PLOW_CHAT_SOURCE").unwrap_or_default();
    match set.strip_prefix("dir:") {
        Some(path) if !path.is_empty() => Ok(dir::Dir::new(path.into())),
        _ => Err(Failure::new(
            crate::failure::NOT_CONFIGURED,
            "This test build reads chats from PLOW_CHAT_SOURCE=dir:PATH, which isn't set.".into(),
        )),
    }
}

/// The source `plow mcp claude` uses in this build: Plow chat, as the
/// agent whose credential this machine has.
#[cfg(not(feature = "test-source"))]
pub fn configured() -> Result<super::live::Live, Failure> {
    Ok(super::live::Live::new(crate::auth::Sources::from_env()))
}

#[cfg(any(test, feature = "test-source"))]
pub mod dir {
    //! The agent `agt_test`'s chats as files: each `<chat>.jsonl` in the
    //! folder holds the chat's Plow message records, one a line, oldest
    //! first. A message arrives by appending its line.

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::{Agent, Chat, Mark, Message, Source, Unread};
    use crate::api::Client;
    use crate::failure::{FAILED, Failure, NOT_CONFIGURED};

    pub struct Dir {
        folder: PathBuf,
        base: String,
        /// Until first read: what the folder holds came while none received.
        sweep: AtomicBool,
    }

    impl Dir {
        pub fn new(folder: PathBuf) -> Dir {
            let base = format!("dir:{}", folder.display());
            Dir {
                folder,
                base,
                sweep: AtomicBool::new(true),
            }
        }

        fn read(&self, chat: &str) -> Result<Vec<Message>, Failure> {
            let path = self.folder.join(format!("{chat}.jsonl"));
            let text = std::fs::read_to_string(&path).map_err(|e| broken(&path, e))?;
            (text.lines())
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).map_err(|e| broken(&path, e)))
                .collect()
        }
    }

    fn broken(path: &std::path::Path, cause: impl ToString) -> Failure {
        Failure::new(FAILED, format!("Can't read {}.", path.display()))
            .detail("cause", cause.to_string())
    }

    impl Source for Dir {
        fn base(&self) -> &str {
            &self.base
        }

        async fn agent(&self) -> Result<Agent, Failure> {
            Ok(Agent {
                uid: "agt_test".into(),
                name: "test".into(),
                created_at: None,
            })
        }

        /// Each a 1:1 chat, untrusted.
        async fn chats(&self) -> Result<Vec<Chat>, Failure> {
            let listed = std::fs::read_dir(&self.folder).map_err(|e| broken(&self.folder, e))?;
            let mut chats: Vec<String> = (listed.flatten())
                .filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    Some(name.strip_suffix(".jsonl")?.to_owned())
                })
                .collect();
            chats.sort();
            Ok(chats
                .into_iter()
                .map(|uid| Chat {
                    uid,
                    trusted: false,
                    participants: Vec::new(),
                })
                .collect())
        }

        async fn unread(&self, chat: &str, mark: &Mark) -> Result<Option<Unread>, Failure> {
            let mut messages = self.read(chat)?;
            messages.reverse();
            let page = messages.len();
            Ok(Some(mark.unread(messages, page)))
        }

        fn sweeping(&self) -> bool {
            self.sweep.swap(false, Ordering::SeqCst)
        }

        async fn changed(&self) {
            tokio::time::sleep(Duration::from_millis(300)).await
        }

        async fn watch(&self) {
            std::future::pending().await
        }

        async fn client(&self) -> Result<std::sync::Arc<Client>, Failure> {
            Err(Failure::new(
                NOT_CONFIGURED,
                "This test build reads chats from files; it has no Plow chat client.".into(),
            ))
        }
    }
}
