//! The plugin's side of the server: the turn on offer to its module, one at
//! a time. A turn stays on offer, handed out again on every ask, until the
//! module acknowledges it by id: a module that reloads, or whose ack was
//! lost, gets the same turn again and knows it by its id.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::watch;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Turn {
    pub id: String,
    pub text: String,
    #[serde(skip)]
    pub last_inbound: Option<(String, Option<String>, String)>,
}

pub struct Inbox {
    // Session-local. The delivery queue also advances over startup history
    // and outbound messages that the agent never saw.
    read: Mutex<HashMap<String, String>>,
    offer: watch::Sender<Option<Turn>>,
}

impl Inbox {
    pub fn new() -> Inbox {
        Inbox {
            read: Mutex::default(),
            offer: watch::channel(None).0,
        }
    }

    /// A pending turn or request must not overwrite a newer presentation.
    pub fn presented(&self, chat: &str, previous: Option<&str>, uid: &str) {
        let mut read = self.read.lock().unwrap();
        if read.get(chat).map(String::as_str) == previous {
            read.insert(chat.into(), uid.into());
        }
    }

    pub fn last_read(&self, chat: &str) -> Option<String> {
        self.read.lock().unwrap().get(chat).cloned()
    }

    /// Offer `turn` and wait until the module acknowledges it.
    pub async fn deliver(&self, turn: Turn) {
        let id = turn.id.clone();
        let mut offer = self.offer.subscribe();
        self.offer.send_replace(Some(turn));
        let _ = offer
            .wait_for(|offered| offered.as_ref().is_none_or(|turn| turn.id != id))
            .await;
    }

    /// The turn on offer, waiting up to `wait` for one.
    pub async fn next(&self, wait: Duration) -> Option<Turn> {
        let mut offer = self.offer.subscribe();
        let offered = tokio::time::timeout(wait, offer.wait_for(Option::is_some)).await;
        offered.ok()?.ok()?.clone()
    }

    /// The module started the turn `id`. Any other id (a late or repeated
    /// ack) changes nothing.
    pub fn ack(&self, id: &str) {
        self.offer.send_if_modified(|offered| {
            let matches = offered.as_ref().is_some_and(|turn| turn.id == id);
            if matches
                && let Some((chat, previous, uid)) =
                    offered.take().and_then(|turn| turn.last_inbound)
            {
                self.presented(&chat, previous.as_deref(), &uid);
            }
            matches
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn turn(id: &str) -> Turn {
        Turn {
            id: id.into(),
            last_inbound: None,
            text: format!("text of {id}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_is_offered_until_acknowledged() {
        let inbox = Arc::new(Inbox::new());
        let delivering = tokio::spawn({
            let inbox = inbox.clone();
            async move { inbox.deliver(turn("t1")).await }
        });
        let wait = Duration::from_secs(20);
        assert_eq!(inbox.next(wait).await.unwrap().id, "t1");
        // Not acknowledged: asked again, it is handed out again.
        assert_eq!(inbox.next(wait).await.unwrap().id, "t1");
        inbox.ack("other");
        assert!(!delivering.is_finished());
        inbox.ack("t1");
        delivering.await.unwrap();
        assert_eq!(inbox.next(wait).await, None);
    }
}
