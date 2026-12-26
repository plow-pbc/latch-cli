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
//! newest `WINDOW_MESSAGES`), plus the owner's messages from the past day
//! among the `chat::EARLIER` preceding messages and what they answer.
//! Pinned are the last three messages before the citation from that day,
//! whoever sent them, and
//! whatever the cited one and each later owner message reply
//! to, however old, so an owner's "yes" is never judged apart from what it
//! answers. A reply to an attachment answers that attachment, not the
//! text sent with it.

use std::collections::HashSet;
use std::time::Duration;

use jiff::Timestamp;

use super::WINDOW_S;
use super::thread::{Context, IntentRef, Reading, Said, Thread, ThreadSource, Unread};
use crate::plow::Plow;
use crate::plow::chat::{
    self, Chat, History, Message, Participant, Relationship, Reply, Role, Sender,
};

/// The longest a whole read may take.
const READ_WITHIN: Duration = Duration::from_secs(30);
/// How many recent messages from others to keep after the citation.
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
                History::Found { earlier, from } => {
                    Ok(Some(thread(&chat, &earlier, &from, Timestamp::now())))
                }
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
fn label(sender: &Sender, before: bool, embedded: bool) -> String {
    let who = match sender {
        sender if embedded && is_owner(sender) => return "THE OWNER, CONTEXT ONLY".into(),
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

/// What `reply` answers: the attachment it names, as an entry of its own
/// (uid `MESSAGE#PART`), or else the whole message.
fn answered(reply: &Reply) -> Message {
    let target = &*reply.message;
    let attachment = target
        .attachments
        .iter()
        .find(|a| a.part_index.is_some() && a.part_index == reply.part_index);
    match (attachment, reply.part_index) {
        (Some(a), Some(part)) => Message {
            uid: format!("{}#{part}", target.uid),
            body: match &a.filename {
                Some(name) => format!("[an attachment: {name}]"),
                None => "[an attachment]".into(),
            },
            reply_to: None,
            attachments: Vec::new(),
            ..target.clone()
        },
        _ => target.clone(),
    }
}

fn said(m: &Message) -> Said {
    Said {
        text: m.body.clone(),
        at: m.created_at,
        id: Some(m.uid.clone()),
        replies_to: m.reply_to.as_ref().map(|r| answered(r).uid),
    }
}

/// Sign-in codes can appear in sentences or digit groups. Keep currency
/// amounts, which may be limits on the task, separate from following codes.
fn history_text(text: &str) -> String {
    let mut out = String::new();
    let separator = |c: char| !(c.is_numeric() || c.is_whitespace() || c == '-');
    for mut part in text.split_inclusive(separator) {
        if out.ends_with(['$', '€', '£', '¥']) {
            let rest = part.trim_start_matches(char::is_numeric);
            out.push_str(&part[..part.len() - rest.len()]);
            part = rest;
        }
        if part.matches(char::is_numeric).count() >= 4 {
            out.push_str(&part.replace(char::is_numeric, "#"));
        } else {
            out.push_str(part);
        }
    }
    out
}

fn context(m: &Message, before: bool, pinned: bool, embedded: bool) -> Context {
    let mut said = said(m);
    if before && !pinned {
        said.text = history_text(&said.text);
    }
    Context {
        role: label(&m.sender, before, embedded),
        text: said.text,
        at: said.at,
        id: said.id,
        replies_to: said.replies_to,
        pinned,
    }
}

/// The thread a found read gives: `messages` is the cited message and
/// every one after it, oldest first, in `chat`, on the agent's line;
/// `earlier`, the few just before it, oldest first.
fn thread(chat: &Chat, earlier: &[Message], messages: &[Message], now: Timestamp) -> Thread {
    let (cited, later) = messages
        .split_first()
        .expect("a found read holds the cited message");
    let later_owner: Vec<&Message> = later.iter().filter(|m| is_owner(&m.sender)).collect();
    let targets: Vec<Message> = std::iter::once(cited)
        .chain(later_owner.iter().copied())
        .filter_map(|m| m.reply_to.as_ref().map(answered))
        .collect();
    let pinned = |m: &Message| targets.iter().any(|t| t.uid == m.uid);
    let recent = |m: &Message| now.as_second() - m.created_at.as_second() <= WINDOW_S;
    // Prefer history over embedded targets, which lack their own reply
    // links. Stable sorting keeps Plow's order for simultaneous messages.
    let mut seen: HashSet<_> = messages.iter().map(|m| &m.uid).collect();
    let mut before = Vec::new();
    let mut earlier_targets = Vec::new();
    for (i, m) in earlier.iter().enumerate() {
        let adjacent = i + 3 >= earlier.len();
        if recent(m) && (adjacent || is_owner(&m.sender)) && seen.insert(&m.uid) {
            before.push(context(m, true, adjacent || pinned(m), false));
            if is_owner(&m.sender) {
                earlier_targets.extend(m.reply_to.as_ref().map(answered));
            }
        }
    }
    for m in targets.iter().chain(&earlier_targets) {
        if seen.insert(&m.uid) {
            let prior = m.created_at <= cited.created_at;
            before.push(context(m, prior, pinned(m), true));
        }
    }
    before.sort_by_key(|m| m.at);
    let others: Vec<&Message> = later.iter().filter(|m| !is_owner(&m.sender)).collect();
    let recent: Vec<&str> = others
        .iter()
        .filter(|m| !pinned(m) && recent(m))
        .map(|m| m.uid.as_str())
        .collect();
    let recent = &recent[recent.len().saturating_sub(WINDOW_MESSAGES)..];
    let after = others
        .iter()
        .filter(|m| pinned(m) || recent.contains(&m.uid.as_str()));
    Thread {
        room: chat.uid.clone(),
        event: cited.uid.clone(),
        cited: said(cited),
        sender_is_owner: is_owner(&cited.sender),
        later_owner: later_owner.iter().map(|m| said(m)).collect(),
        context: before
            .into_iter()
            .chain(after.map(|m| context(m, false, pinned(m), false)))
            .collect(),
        is_owner_dm: matches!(
            chat.participants.as_slice(),
            [
                _,
                Participant::Member {
                    role: Role::Owner,
                    ..
                }
            ]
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
