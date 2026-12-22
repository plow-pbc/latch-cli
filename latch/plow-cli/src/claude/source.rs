//! Where the agent's chats and their messages come from: Plow chat (see
//! `live`), or, in builds with the `test-source` feature, local files.

use serde::Deserialize;

use crate::api::{Agent, Client};
use crate::failure::Failure;

/// Receiving began: at this server's start, or on a connection at `at`
/// after a drop, Plow last heard from at `heard`.
pub enum Began {
    Start,
    Again {
        at: jiff::Timestamp,
        heard: jiff::Timestamp,
    },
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
    /// When it was sent, unless Plow's time can't be read. None on a
    /// reaction's turn: the time Plow gives is its message's.
    #[serde(default, rename = "created_at")]
    pub sent: Option<jiff::Timestamp>,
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
        uid: Option<String>,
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
        /// What the agent is called; Plow falls back to its line's name.
        #[serde(default)]
        name: Option<String>,
        /// The member the agent works for.
        #[serde(default)]
        represents_participant_uid: Option<String>,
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

pub trait Source: Send + Sync + 'static {
    /// The API base the agent is reached through, part of what receiving is
    /// kept under.
    fn base(&self) -> &str;

    fn agent(&self) -> impl Future<Output = Result<Agent, Failure>> + Send;

    /// The agent's chats.
    fn chats(&self) -> impl Future<Output = Result<Vec<Chat>, Failure>> + Send;

    /// The chat's messages not in `handed`, back to the oldest one that is,
    /// oldest first; all of them when `handed` is empty. A chat is sorted by
    /// when each message was sent, so one that arrived late is among those
    /// handed over, not after them.
    fn after(
        &self,
        chat: &str,
        handed: &[String],
    ) -> impl Future<Output = Result<Vec<Message>, Failure>> + Send;

    /// The id of the chat's newest message.
    fn newest(&self, chat: &str) -> impl Future<Output = Result<Option<String>, Failure>> + Send;

    /// The reactions added since last asked: Plow's event id for each, and
    /// the message it is on, sender as who reacted. They keep no cursor.
    fn reactions(&self) -> impl Future<Output = Vec<(String, Message)>> + Send {
        async { Vec::new() }
    }

    /// When receiving last began, if it did since last asked.
    fn began(&self) -> Option<Began> {
        None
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
    use std::time::Duration;

    use super::{Agent, Chat, Message, Source};
    use crate::api::Client;
    use crate::failure::{FAILED, Failure, NOT_CONFIGURED};

    pub struct Dir {
        folder: PathBuf,
        base: String,
    }

    impl Dir {
        pub fn new(folder: PathBuf) -> Dir {
            let base = format!("dir:{}", folder.display());
            Dir { folder, base }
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
                line_uid: String::new(),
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

        async fn after(&self, chat: &str, handed: &[String]) -> Result<Vec<Message>, Failure> {
            let mut messages = self.read(chat)?;
            if let Some(at) = messages.iter().position(|m| handed.contains(&m.uid)) {
                messages.drain(..=at);
            }
            messages.retain(|m| !handed.contains(&m.uid));
            Ok(messages)
        }

        async fn newest(&self, chat: &str) -> Result<Option<String>, Failure> {
            Ok(self.read(chat)?.pop().map(|m| m.uid))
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
