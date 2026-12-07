//! The turn on offer to the plugin's module, one at a time. It stays on
//! offer, handed out again on every ask, until the module acknowledges it
//! by id: a module that reloads, or whose ack was lost, gets the same turn
//! again and knows it by its id.

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Turn {
    pub id: String,
    pub text: String,
    #[serde(skip)]
    pub chat: String,
}

pub struct Inbox {
    offer: watch::Sender<Option<Turn>>,
    /// Whether the module has called yet.
    called: watch::Sender<bool>,
    started: Instant,
}

/// How long a session's module has, from the server's start, to call
/// before a `join` says it isn't there.
pub const FIRST_CALL: Duration = Duration::from_secs(10);

impl Inbox {
    pub fn new() -> Inbox {
        Inbox {
            offer: watch::channel(None).0,
            called: watch::channel(false).0,
            started: Instant::now(),
        }
    }

    /// Offer `turn` and wait until it is taken off offer: acknowledged, or
    /// withdrawn by `withdraw`.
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
        self.called.send_replace(true);
        let mut offer = self.offer.subscribe();
        let offered = tokio::time::timeout(wait, offer.wait_for(Option::is_some)).await;
        offered.ok()?.ok()?.clone()
    }

    /// The module started the turn `id`. Any other id (a late or repeated
    /// ack) changes nothing.
    pub fn ack(&self, id: &str) {
        self.called.send_replace(true);
        self.take_off(|turn| turn.id == id);
    }

    /// Take the turn of `chat` off offer, if it is on offer.
    pub fn withdraw(&self, chat: &str) {
        self.take_off(|turn| turn.chat == chat);
    }

    fn take_off(&self, which: impl Fn(&Turn) -> bool) {
        self.offer.send_if_modified(|offered| {
            let matches = offered.as_ref().is_some_and(&which);
            if matches {
                *offered = None;
            }
            matches
        });
    }

    /// Whether the module has called, waiting for it until `FIRST_CALL`
    /// after the server started.
    pub async fn module_called(&self) -> bool {
        let mut called = self.called.subscribe();
        let by = self.started + FIRST_CALL;
        tokio::time::timeout_at(by, called.wait_for(|called| *called))
            .await
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn turn(id: &str, chat: &str) -> Turn {
        Turn {
            id: id.into(),
            text: format!("text of {id}"),
            chat: chat.into(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_is_offered_until_acknowledged() {
        let inbox = Arc::new(Inbox::new());
        let delivering = tokio::spawn({
            let inbox = inbox.clone();
            async move { inbox.deliver(turn("t1", "c")).await }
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

    #[tokio::test(start_paused = true)]
    async fn leaving_a_chat_withdraws_its_turn() {
        let inbox = Arc::new(Inbox::new());
        let delivering = tokio::spawn({
            let inbox = inbox.clone();
            async move { inbox.deliver(turn("t1", "c")).await }
        });
        tokio::task::yield_now().await;
        inbox.withdraw("d");
        assert!(inbox.next(Duration::ZERO).await.is_some());
        inbox.withdraw("c");
        delivering.await.unwrap();
        assert_eq!(inbox.next(Duration::ZERO).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_that_never_calls_is_noticed_after_the_first_call_window() {
        let inbox = Inbox::new();
        let started = Instant::now();
        assert!(!inbox.module_called().await);
        assert_eq!(started.elapsed(), FIRST_CALL);
        inbox.ack("none");
        assert!(inbox.module_called().await);
    }
}
