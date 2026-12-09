//! Reading a cited Plow message (`cht_…/msg_…`) from Plow chat, as the host
//! with its own login, never the agent's. The cited chat counts only when
//! its own agent is on the calling agent's line. Its messages are read
//! from the newest back to the cited one, within `PAGES` pages and one
//! deadline (`crate::plow::chat`).
//!
//! A message is the owner's when Plow names its sender a member with the
//! owner's role; whatever an agent sends through Plow's API is its own,
//! never the owner's. The judge is shown the cited message, the owner's
//! later messages, and others' later messages as context (the past day's,
//! newest `WINDOW_MESSAGES`); and, pinned whatever their age, the message
//! the cited one replies to and those each later owner message replies to,
//! so an owner's "yes" is never judged apart from what it answers.

use std::time::Duration;

use jiff::Timestamp;

use super::thread::{Context, IntentRef, Reading, Said, Thread, ThreadSource, Unread};
use crate::plow::Plow;
use crate::plow::chat::{self, Chat, History, Message, Participant, Relationship, Role, Sender};

/// The longest a whole read may take.
const READ_WITHIN: Duration = Duration::from_secs(30);
/// How far back others' messages after the cited one are context, and
/// how many of the newest.
const WINDOW_S: i64 = 24 * 60 * 60;
const WINDOW_MESSAGES: usize = 50;

/// The host's Plow chat reader, on the host's own Plow client.
pub struct PlowReader {
    plow: Plow,
    pub(super) within: Duration,
}

impl PlowReader {
    pub fn new(plow: Plow) -> PlowReader {
        PlowReader {
            plow,
            within: READ_WITHIN,
        }
    }
}

impl ThreadSource for PlowReader {
    /// Reads `intent` for the agent whose Plow uid is `agent`.
    fn read<'a>(&'a self, intent: &'a IntentRef, agent: &'a str) -> Reading<'a> {
        Box::pin(async move {
            let read = chat::Read::new(&self.plow, self.within);
            let line = read.line(agent).await.map_err(unread)?;
            let chat = read.chat(&intent.room).await.map_err(unread)?;
            if chat.line() != Some(line.as_str()) {
                return Err(Unread {
                    reason: "not_shared",
                    why: "the cited chat isn't on the agent's line".into(),
                });
            }
            match read
                .back_to(&intent.room, &intent.event)
                .await
                .map_err(unread)?
            {
                History::Found(messages) => Ok(Some(thread(&chat, &messages, Timestamp::now()))),
                History::Exhausted => Ok(None),
                History::PageLimit => Err(Unread {
                    reason: "history_incomplete",
                    why: format!(
                        "the cited message isn't among the chat's newest {} messages",
                        chat::PAGES * chat::PAGE
                    ),
                }),
            }
        })
    }
}

/// The gatekeeper's reason for a read that failed: a cut-off read is
/// incomplete history.
fn unread(unread: chat::Unread) -> Unread {
    let reason = match unread {
        chat::Unread::NotFound => "intent_not_found",
        chat::Unread::Deadline => "history_incomplete",
        chat::Unread::Denied | chat::Unread::Failed(_) => "thread_unreadable",
    };
    Unread {
        reason,
        why: unread.to_string(),
    }
}

fn is_owner(sender: &Sender) -> bool {
    matches!(
        sender,
        Sender::Member {
            role: Role::Owner,
            ..
        }
    )
}

/// Who sent `sender`'s message, as the judge reads it.
fn label(sender: &Sender, before: bool) -> String {
    let who = match sender {
        Sender::Member {
            role: Role::Owner, ..
        } => "THE OWNER".into(),
        Sender::Member { display_name, .. } => format!("SOMEONE ELSE ({display_name})"),
        Sender::Agent {
            relationship: Relationship::Own,
        } => "THIS AGENT".into(),
        Sender::Agent {
            relationship: Relationship::Peer,
        } => "ANOTHER AGENT".into(),
        Sender::System => "PLOW".into(),
    };
    match before {
        true => format!("{who}, BEFORE THE CITED MESSAGE"),
        false => who,
    }
}

fn said(m: &Message) -> Said {
    Said {
        text: m.body.clone(),
        at: m.created_at,
        id: Some(m.uid.clone()),
        replies_to: m.reply_to.as_ref().map(|r| r.message.uid.clone()),
    }
}

fn context(m: &Message, before: bool, pinned: bool) -> Context {
    let said = said(m);
    Context {
        role: label(&m.sender, before),
        text: said.text,
        at: said.at,
        id: said.id,
        replies_to: said.replies_to,
        pinned,
    }
}

/// The thread a found read gives: `messages` is the cited message and
/// every one after it, oldest first, in `chat`, on the agent's line.
fn thread(chat: &Chat, messages: &[Message], now: Timestamp) -> Thread {
    let (cited, later) = messages
        .split_first()
        .expect("a found read holds the cited message");
    let later_owner: Vec<&Message> = later.iter().filter(|m| is_owner(&m.sender)).collect();
    let targets: Vec<&Message> = std::iter::once(cited)
        .chain(later_owner.iter().copied())
        .filter_map(|m| m.reply_to.as_ref().map(|r| &*r.message))
        .collect();
    let pinned = |m: &Message| targets.iter().any(|t| t.uid == m.uid);
    let mut before: Vec<&Message> = targets
        .iter()
        .copied()
        .filter(|t| !messages.iter().any(|m| m.uid == t.uid))
        .collect();
    before.sort_by(|a, b| (a.created_at, &a.uid).cmp(&(b.created_at, &b.uid)));
    before.dedup_by(|a, b| a.uid == b.uid);
    let others: Vec<&Message> = later.iter().filter(|m| !is_owner(&m.sender)).collect();
    let recent: Vec<&str> = others
        .iter()
        .filter(|m| !pinned(m) && now.as_second() - m.created_at.as_second() <= WINDOW_S)
        .map(|m| m.uid.as_str())
        .collect();
    let recent = &recent[recent.len().saturating_sub(WINDOW_MESSAGES)..];
    let after = others
        .iter()
        .filter(|m| pinned(m) || recent.contains(&m.uid.as_str()));
    let members = chat.participants.get(1..).unwrap_or_default();
    Thread {
        room: chat.uid.clone(),
        event: cited.uid.clone(),
        cited: said(cited),
        sender_is_owner: is_owner(&cited.sender),
        later_owner: later_owner.iter().map(|m| said(m)).collect(),
        context: before
            .iter()
            .map(|m| context(m, true, true))
            .chain(after.map(|m| context(m, false, pinned(m))))
            .collect(),
        is_owner_dm: matches!(
            members,
            [Participant::Member {
                role: Role::Owner,
                ..
            }]
        ),
        // The line check above: the chat's own agent is this agent.
        shared: true,
        // Plow chat has no thread to close and no unsend.
        closed: false,
        redacted: false,
        complete: true,
    }
}

#[cfg(test)]
mod tests;
