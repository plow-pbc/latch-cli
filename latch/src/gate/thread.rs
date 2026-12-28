//! Where the gatekeeper reads the owner's message an agent cites, and the
//! owner's later messages in its thread (or its room or chat, when it has
//! no thread). The host reads them itself, as one of the owner's own
//! devices; the agent supplies only the reference, never a message's text.
//! A Plow message (`cht_…/msg_…`) is read from Plow chat (`plow.rs`), any
//! other citation from Swarm (`swarm.rs`).

use std::future::Future;
use std::pin::Pin;

use jiff::Timestamp;

/// A cited message: `<room>/<event>`, or a Plow `<chat>/<message>`.
#[derive(Clone, Debug, PartialEq)]
pub struct IntentRef {
    pub room: String,
    pub event: String,
}

impl IntentRef {
    /// `<room>/<event>`, split at its last `/`: Swarm room and event ids
    /// hold no `/`, but a room alias may.
    pub fn parse(text: &str) -> Option<IntentRef> {
        let (room, event) = text.trim().rsplit_once('/')?;
        (!room.is_empty() && !event.is_empty() && !event.contains(char::is_whitespace)).then(|| {
            IntentRef {
                room: room.to_string(),
                event: event.to_string(),
            }
        })
    }

    /// Whether this cites a Plow message: a `cht_` chat's `msg_` message.
    pub fn is_plow(&self) -> bool {
        plow_format(&self.room, &self.event)
    }
}

fn plow_format(room: &str, event: &str) -> bool {
    room.starts_with("cht_") && event.starts_with("msg_")
}

/// One message as the judge reads it. A Plow message has its uid, and
/// the uid of the message it replies to; a Swarm one has neither.
#[derive(Clone, Debug)]
pub struct Said {
    pub text: String,
    pub at: Timestamp,
    pub id: Option<String>,
    pub replies_to: Option<String>,
}

/// Someone else's message, labelled by the role their account has, read
/// as context only. A pinned one is what an owner message replies to: the
/// judge is always shown it.
#[derive(Clone, Debug)]
pub struct Context {
    pub role: String,
    pub text: String,
    pub at: Timestamp,
    pub id: Option<String>,
    pub replies_to: Option<String>,
    pub pinned: bool,
}

/// Mark the offer in server order, before trimming or inserting unrelated
/// reply targets. A guest breaks the offer but never cancels an owner limit.
pub(super) fn exchange(before: &mut [Context], reply: Option<&str>) {
    let mut open = true;
    let mut nearest = true;
    for c in before.iter_mut().rev() {
        match c.role.as_str() {
            "THIS AGENT, BEFORE THE CITED MESSAGE" | "OWNER'S AGENT, BEFORE THE CITED MESSAGE" => {
                nearest = false;
                if reply.map_or(open, |id| c.id.as_deref() == Some(id)) {
                    c.role.push_str(", PROPOSAL");
                    c.pinned = true;
                }
            }
            "THE OWNER, BEFORE THE CITED MESSAGE" => open &= nearest,
            "PLOW, BEFORE THE CITED MESSAGE" => (),
            _ => {
                c.pinned |= nearest && open && reply.is_none();
                open = false;
            }
        }
    }
    let owner = |c: &Context| c.role == "THE OWNER, BEFORE THE CITED MESSAGE";
    for c in before.iter_mut().skip_while(|c| owner(c)) {
        c.pinned |= owner(c);
    }
}

/// The cited message and what followed it.
#[derive(Clone, Debug)]
pub struct Thread {
    /// The cited message's room and event ids as the reader resolved them:
    /// the room's id, never an alias.
    pub room: String,
    pub event: String,
    /// The cited message, and whether the server says the owner (or a
    /// phone account that speaks for the owner) sent it.
    pub cited: Said,
    pub sender_is_owner: bool,
    /// The server-recorded Plow member uid, independent of its display name,
    /// when one answer held the cited message and all after it.
    pub plow_author: Option<String>,
    /// The verified Swarm sender when present in the room on a named device.
    pub swarm_sender: Option<String>,
    /// The owner's messages after the cited one, oldest first.
    pub later_owner: Vec<Said>,
    /// Everyone else's messages around it, oldest first. May be capped.
    pub context: Vec<Context>,
    /// Whether the room is the agent's own 1:1 room with the owner: its
    /// Swarm DM with them, or its iMessage-bridge room.
    pub is_owner_dm: bool,
    /// Whether the agent and the owner have both joined the room.
    pub shared: bool,
    /// Whether the owner closed the thread (✅ or ❌ on its root).
    pub closed: bool,
    /// Whether it stopped being `open` while the host was reading it.
    pub changed: bool,
    /// Whether someone redacted another's message or reaction after the
    /// cited message (or the root it replies in).
    pub redacted: bool,
    /// Whether every owner message after the cited one was read.
    pub complete: bool,
}

impl Thread {
    /// Whether what the owner said in it can still be weighed.
    pub fn open(&self) -> bool {
        super::unusable_history(self).is_none()
    }

    /// The cited message, as the audit names it.
    pub fn key(&self) -> String {
        let source = match plow_format(&self.room, &self.event) {
            true => "plow",
            false => "swarm",
        };
        format!("{source}:{}/{}", self.room, self.event)
    }
}

/// Why a citation gives no thread: the gatekeeper's reason, and what went
/// wrong, for the host's log (never a token or a message's text). Any
/// error a reader doesn't name is `thread_unreadable`.
#[derive(Clone, Debug)]
pub struct Unread {
    pub reason: &'static str,
    pub why: String,
}

impl From<String> for Unread {
    fn from(why: String) -> Unread {
        Unread {
            reason: "thread_unreadable",
            why,
        }
    }
}

impl From<&str> for Unread {
    fn from(why: &str) -> Unread {
        Unread::from(why.to_string())
    }
}

/// A read's outcome: the thread, `None` when there is no such message in
/// that room, or why it gives none (the reader's error, a timeout, a
/// message it could not decrypt, a chat the agent isn't in).
pub type Reading<'a> = Pin<Box<dyn Future<Output = Result<Option<Thread>, Unread>> + Send + 'a>>;

/// Reads a cited intent for `agent`: its Swarm account for a Swarm
/// citation, its Plow uid for a Plow one.
pub trait ThreadSource: Send + Sync {
    fn read<'a>(&'a self, intent: &'a IntentRef, agent: &'a str) -> Reading<'a>;
}

/// The host's readers, each citation read by the one its format names:
/// a Plow message by `plow`, any other by `swarm`. A failure in one is
/// never retried in the other.
pub struct ByFormat {
    pub swarm: Box<dyn ThreadSource>,
    pub plow: Box<dyn ThreadSource>,
}

impl ThreadSource for ByFormat {
    fn read<'a>(&'a self, intent: &'a IntentRef, agent: &'a str) -> Reading<'a> {
        match intent.is_plow() {
            true => self.plow.read(intent, agent),
            false => self.swarm.read(intent, agent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::IntentRef;

    #[test]
    fn a_reference_is_a_room_and_an_event() {
        let r = IntentRef::parse("!abc:plow.co/$ev1").unwrap();
        assert_eq!(
            (r.room.as_str(), r.event.as_str()),
            ("!abc:plow.co", "$ev1")
        );
        for bad in ["", "room", "/ev", "room/", "room/e v"] {
            assert_eq!(IntentRef::parse(bad), None, "{bad:?}");
        }
    }
}
