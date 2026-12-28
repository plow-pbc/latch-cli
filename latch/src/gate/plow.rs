//! Reading a cited Plow message (`cht_…/msg_…`) from Plow chat, as the host
//! with its own login, never the agent's. The cited chat counts only when
//! its own agent is on the calling agent's line. Its messages are read
//! from the newest back to the cited one, within `PAGES` pages and one
//! deadline (`crate::plow::chat`).
//!
//! Plow identifies the owner by member role. The judge reads the citation,
//! every later owner message, and the past day's context: up to 50 later
//! messages from others and owner messages among the preceding `chat::EARLIER`.
//! Keep the adjacent exchange for a citation without a link, and what it
//! and later owner messages answer, however old. An attachment reply answers
//! that attachment alone.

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
                History::Found {
                    earlier,
                    from,
                    whole,
                } => {
                    let mut thread = thread(&chat, &earlier, &from, Timestamp::now());
                    thread.plow_author = thread.plow_author.filter(|_| whole);
                    Ok(Some(thread))
                }
                History::Exhausted => Ok(None),
                History::PageLimit => Err(Unread {
                    reason: "history_incomplete",
                    why: "the messages from the cited one to the newest can't all be read".into(),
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
fn label(chat: &Chat, sender: &Sender, before: bool, embedded: bool) -> String {
    let who = match sender {
        sender if embedded && is_owner(sender) => return "THE OWNER, LIMITS ONLY".into(),
        Sender::Member {
            role: Role::Owner, ..
        } => "THE OWNER".into(),
        Sender::Member { display_name, .. } => format!("SOMEONE ELSE ({display_name})"),
        Sender::Agent {
            relationship: Relationship::Own,
            ..
        } => "THIS AGENT".into(),
        Sender::Agent {
            represents_participant_uid: Some(id), ..
        } if chat.participants.iter().any(|p| {
            matches!(p, Participant::Member { role: Role::Owner, uid, .. } if !uid.is_empty() && uid == id)
        }) => "OWNER'S AGENT".into(),
        Sender::Agent { .. } => "ANOTHER AGENT".into(),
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

fn context(chat: &Chat, m: &Message, before: bool, pinned: bool, embedded: bool) -> Context {
    let said = said(m);
    Context {
        role: label(chat, &m.sender, before, embedded),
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
    let citation = said(cited);
    let reply = citation.replies_to.as_deref();
    let mut history: Vec<_> = earlier
        .iter()
        .map(|m| context(chat, m, true, pinned(m), false))
        .collect();
    super::thread::exchange(&mut history, reply);
    for (i, (m, mut entry)) in earlier.iter().zip(history).enumerate() {
        let adjacent = i + 3 >= earlier.len();
        let owner = is_owner(&m.sender);
        entry.pinned |= adjacent && (recent(m) || reply.is_none());
        if (entry.pinned || recent(m) && owner) && seen.insert(&m.uid) {
            before.push(entry);
            if recent(m) && owner {
                earlier_targets.extend(m.reply_to.as_ref().map(answered));
            }
        }
    }
    for m in targets.iter().chain(&earlier_targets) {
        if seen.insert(&m.uid) {
            let prior = m.created_at <= cited.created_at;
            let mut entry = context(chat, m, prior, pinned(m), true);
            if reply == Some(&m.uid) {
                super::thread::exchange(std::slice::from_mut(&mut entry), reply);
            }
            before.push(entry);
        }
    }
    before.sort_by_key(|m| m.at);
    // A withheld correction may supersede even a pinned earlier request.
    // Walk newest first so only the older history loses authority.
    before.reverse();
    let mut withheld = false;
    before.retain_mut(|m| {
        if withheld && !m.pinned {
            return false;
        }
        if withheld && m.role == "THE OWNER, BEFORE THE CITED MESSAGE" {
            m.role = "THE OWNER, LIMITS ONLY".into();
        }
        m.text = crate::redact::history_text(&m.text).unwrap_or_else(|| {
            withheld = true;
            "[withheld: may contain a code]".into()
        });
        m.pinned || !withheld
    });
    before.reverse();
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
        cited: citation,
        sender_is_owner: matches!(&cited.sender, Sender::Member {role: Role::Owner, uid, ..}
            if !uid.is_empty() && chat.participants.iter().any(|p| matches!(p,
                Participant::Member { role: Role::Owner, uid: owner, .. } if uid == owner))),
        plow_author: match &cited.sender {
            Sender::Member { uid, .. } => Some(uid.clone()),
            _ => None,
        },
        swarm_sender: None,
        later_owner: later_owner.iter().map(|m| said(m)).collect(),
        context: before
            .into_iter()
            .chain(after.map(|m| context(chat, m, false, pinned(m), false)))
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
        changed: false,
        redacted: false,
        complete: true,
    }
}

#[cfg(test)]
mod tests;
