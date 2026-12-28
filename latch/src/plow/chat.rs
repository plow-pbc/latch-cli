//! Reading Plow chat as a host, with the host's own login: which line an
//! agent serves, one chat, and a chat's messages from the newest back to
//! one of them. A whole read is bounded twice: by `LIMITS`, and by one
//! deadline over every request it makes.
//!
//! A failure here says what went wrong in Plow's status alone: never
//! Plow's body, a token or a message's text, since the gatekeeper logs it.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use jiff::Timestamp;
use serde::Deserialize;
use tokio::time::Instant;

use super::{Plow, bad_answer};
use crate::failure::Failure;

/// How many of the newest messages a read asks for, then asks for again if
/// that isn't enough: the most Plow gives.
const LIMITS: [usize; 2] = [100, 1000];
/// The most messages just before the found one a read keeps.
pub const EARLIER: usize = 50;

/// A line, by its uid.
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct LineRef {
    pub uid: String,
}

/// A chat as Plow describes it: who is in it, its own agent first.
#[derive(Deserialize, Clone, Debug)]
pub struct Chat {
    pub uid: String,
    pub participants: Vec<Participant>,
}

impl Chat {
    /// The line of the chat's own agent: Plow lists it first, as `self`.
    pub fn line(&self) -> Option<&str> {
        match self.participants.first()? {
            Participant::Agent {
                line,
                relationship: Relationship::Own,
            } => Some(&line.uid),
            _ => None,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Participant {
    Agent {
        line: LineRef,
        relationship: Relationship,
    },
    Member {
        uid: String,
        role: Role,
        display_name: String,
    },
}

/// An agent's place in a chat: the chat's own (`self`), or another line
/// in it (`peer`).
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Relationship {
    #[serde(rename = "self")]
    Own,
    #[serde(rename = "peer")]
    Peer,
}

/// A member's standing, as Plow matched their handle against the account
/// owner's.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Member,
}

/// Who sent a message.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Sender {
    Agent {
        represents_participant_uid: Option<String>,
        relationship: Relationship,
    },
    Member {
        uid: String,
        role: Role,
        display_name: String,
    },
    /// Plow itself.
    System,
}

/// One message, its text as sent (`format=text_decorations`).
#[derive(Deserialize, Clone, Debug)]
pub struct Message {
    pub uid: String,
    pub body: String,
    pub sender: Sender,
    pub created_at: Timestamp,
    /// The message this one answers, in the same chat, when Plow has it.
    #[serde(default)]
    pub reply_to: Option<Reply>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Reply {
    /// The part of `message` answered, when Plow knows it: its text, or
    /// one of its attachments.
    #[serde(default)]
    pub part_index: Option<u32>,
    /// Without its own `reply_to`: Plow embeds one level.
    pub message: Box<Message>,
}

/// A file sent with a message: the part of it at `part_index`.
#[derive(Deserialize, Clone, Debug)]
pub struct Attachment {
    #[serde(default)]
    pub part_index: Option<u32>,
    #[serde(default)]
    pub filename: Option<String>,
}

/// One page of a chat's messages, newest first.
#[derive(Deserialize)]
pub struct Page {
    pub data: Vec<Message>,
    pub has_more: bool,
}

/// How far back a read went for a message.
#[derive(Debug)]
pub enum History {
    /// The message, then every one after it, oldest first (`from`); and
    /// up to `EARLIER` messages just before it, oldest first (`earlier`),
    /// from its page and, while pages are left, the next one.
    Found {
        earlier: Vec<Message>,
        from: Vec<Message>,
    },
    /// The chat's whole history was read, and the message isn't in it.
    Exhausted,
    /// The most Plow gives was read, there are more, and it wasn't in them.
    PageLimit,
}

/// Why a read has no answer.
#[derive(Debug)]
pub enum Unread {
    /// Plow has no such agent or chat for the host's login.
    NotFound,
    /// The host's login may not read it.
    Denied,
    /// The read's deadline passed.
    Deadline,
    /// Plow couldn't be reached, failed, or answered something else.
    Failed(Failure),
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Unread::NotFound => f.write_str("Plow has no such agent or chat for this host"),
            Unread::Denied => f.write_str("Plow won't let this host's login read that chat"),
            Unread::Deadline => f.write_str("reading the chat from Plow took too long"),
            Unread::Failed(failure) => f.write_str(&failure.message),
        }
    }
}

impl From<Failure> for Unread {
    fn from(failure: Failure) -> Unread {
        match failure.code.as_str() {
            "not_found" => Unread::NotFound,
            "plow_denied" => Unread::Denied,
            _ => Unread::Failed(failure),
        }
    }
}

/// A uid goes into a request's path or query as it is, so one holding
/// anything but letters, digits, `_` and `-` names nothing in Plow.
fn checked(uid: &str) -> Result<&str, Unread> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !uid.is_empty() && uid.chars().all(plain) {
        Ok(uid)
    } else {
        Err(Unread::NotFound)
    }
}

impl Plow {
    /// A chat of the account's, with its participants.
    pub async fn chat(&self, chat_uid: &str) -> Result<Chat, Failure> {
        let url = format!("{}/v1/chats/{chat_uid}", self.api_url);
        let response = self.send(self.http.get(url)).await?;
        response.json().await.map_err(|_| bad_answer())
    }

    /// `chat_uid`'s newest `limit` messages, newest first.
    pub async fn messages(&self, chat_uid: &str, limit: usize) -> Result<Page, Failure> {
        let url = format!(
            "{}/v1/chats/{chat_uid}/messages?limit={limit}&format=text_decorations",
            self.api_url
        );
        let response = self.send(self.http.get(url)).await?;
        response.json().await.map_err(|_| bad_answer())
    }
}

/// One read of Plow chat: every request it makes shares one deadline.
pub struct Read<'a> {
    plow: &'a Plow,
    until: Instant,
}

impl<'a> Read<'a> {
    /// A read that must be done within `within` from now.
    pub fn new(plow: &'a Plow, within: Duration) -> Read<'a> {
        Read {
            plow,
            until: Instant::now() + within,
        }
    }

    async fn within<T>(&self, ask: impl Future<Output = Result<T, Failure>>) -> Result<T, Unread> {
        tokio::time::timeout_at(self.until, ask)
            .await
            .map_err(|_| Unread::Deadline)?
            .map_err(Unread::from)
    }

    /// The uid of the line `agent_uid` serves.
    pub async fn line(&self, agent_uid: &str) -> Result<String, Unread> {
        let agent = self.within(self.plow.agent(checked(agent_uid)?)).await?;
        Ok(agent.line.uid)
    }

    /// The chat `chat_uid`.
    pub async fn chat(&self, chat_uid: &str) -> Result<Chat, Unread> {
        self.within(self.plow.chat(checked(chat_uid)?)).await
    }

    /// `chat_uid`'s messages from the newest back to `message_uid`, all from
    /// one answer: between two, a late stop could arrive unseen.
    pub async fn back_to(&self, chat_uid: &str, message_uid: &str) -> Result<History, Unread> {
        let chat_uid = checked(chat_uid)?;
        for limit in LIMITS {
            let page = self.within(self.plow.messages(chat_uid, limit)).await?;
            let mut read = page.data;
            let all = !page.has_more || limit == LIMITS[1];
            match read.iter().position(|m| m.uid == message_uid) {
                Some(at) if all || read.len() > at + EARLIER => {
                    let mut earlier = read.split_off(at + 1);
                    earlier.truncate(EARLIER);
                    earlier.reverse();
                    read.reverse();
                    return Ok(History::Found {
                        earlier,
                        from: read,
                    });
                }
                None if !page.has_more => return Ok(History::Exhausted),
                _ => {}
            }
        }
        Ok(History::PageLimit)
    }
}

#[cfg(test)]
mod tests;
