//! Reading Plow chat as a host, with the host's own login: which line an
//! agent serves, one chat, and a chat's messages from the newest back to
//! one of them. A whole read is bounded twice: by `PAGES` pages of `PAGE`
//! messages, and by one deadline over every request it makes, so a citation
//! costs at most two fixed requests and `PAGES` pages.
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

/// The messages one page asks for: the most Plow gives.
pub const PAGE: usize = 100;
/// The most pages a read asks for before it gives up on finding a message.
pub const PAGES: usize = 10;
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
    /// `whole` when all of `from` came in one answer, the last one: joining
    /// answers can miss a message delivered late.
    Found {
        earlier: Vec<Message>,
        from: Vec<Message>,
        whole: bool,
    },
    /// The chat's whole history was read, and the message isn't in it.
    Exhausted,
    /// `PAGES` pages were read, there are more, and it wasn't in them; or a
    /// whole page of messages came during the read.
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

    /// The page of `chat_uid`'s messages just older than `after`, or its
    /// newest page.
    pub async fn messages(&self, chat_uid: &str, after: Option<&str>) -> Result<Page, Failure> {
        let mut url = format!(
            "{}/v1/chats/{chat_uid}/messages?limit={PAGE}&format=text_decorations",
            self.api_url
        );
        if let Some(after) = after {
            url.push_str(&format!("&starting_after={after}"));
        }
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

    /// `chat_uid`'s messages from the newest back to `message_uid`.
    pub async fn back_to(&self, chat_uid: &str, message_uid: &str) -> Result<History, Unread> {
        let chat_uid = checked(chat_uid)?;
        let mut read: Vec<Message> = Vec::new();
        for asked in 1..=PAGES {
            let after = read.last().map(|oldest| oldest.uid.as_str());
            let page = self.within(self.plow.messages(chat_uid, after)).await?;
            let more = page.has_more && !page.data.is_empty();
            if let Some(at) = page.data.iter().position(|m| m.uid == message_uid) {
                let mut data = page.data.into_iter();
                read.extend(data.by_ref().take(at + 1));
                let newest = read[0].uid.clone();
                read.reverse();
                let mut earlier: Vec<Message> = data.take(EARLIER).collect();
                let further = earlier.len() < EARLIER && more && asked < PAGES;
                if further {
                    let oldest = earlier.last().unwrap_or(&read[0]).uid.clone();
                    // Earlier messages are context only: the read stands
                    // without them.
                    if let Ok(next) = self
                        .within(self.plow.messages(chat_uid, Some(&oldest)))
                        .await
                    {
                        let wanted = EARLIER - earlier.len();
                        earlier.extend(next.data.into_iter().take(wanted));
                    }
                }
                earlier.reverse();
                // An owner's stop may have come while older pages were read.
                let mut whole = true;
                if asked > 1 || further {
                    let page = self.within(self.plow.messages(chat_uid, None)).await?;
                    let mut page = page.data;
                    if let Some(at) = page.iter().position(|m| m.uid == message_uid) {
                        page.truncate(at + 1);
                        read.clear();
                    } else if page.iter().any(|m| m.uid == newest) {
                        // One delivered late can sort among those already read.
                        read.retain(|m| !page.iter().any(|again| again.uid == m.uid));
                        whole = false;
                    } else {
                        return Ok(History::PageLimit);
                    }
                    read.extend(page.into_iter().rev());
                }
                return Ok(History::Found {
                    earlier,
                    from: read,
                    whole,
                });
            }
            if !more {
                return Ok(History::Exhausted);
            }
            read.extend(page.data);
        }
        Ok(History::PageLimit)
    }
}

#[cfg(test)]
mod tests;
