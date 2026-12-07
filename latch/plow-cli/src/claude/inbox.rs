//! The plugin's side of the server: the turn on offer to its module, one at
//! a time, and the session id the module's hook runs in. A turn stays on
//! offer, handed out again on every ask, until the module acknowledges it by
//! id: a module that reloads, or whose ack was lost, gets the same turn
//! again and knows it by its id.

use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Turn {
    pub id: String,
    pub text: String,
}

pub struct Inbox {
    offer: watch::Sender<Option<Turn>>,
    /// The Claude Code session the module last said it runs in.
    session: watch::Sender<Option<String>>,
    started: Instant,
}

/// How long the module has, from the server's start, to say which session
/// it runs in before receiving is refused for want of it.
pub const FIRST_CALL: Duration = Duration::from_secs(10);

impl Inbox {
    pub fn new() -> Inbox {
        Inbox {
            offer: watch::channel(None).0,
            session: watch::channel(None).0,
            started: Instant::now(),
        }
    }

    /// Offer `turn` and wait until it is taken off offer: acknowledged, or
    /// withdrawn.
    pub async fn deliver(&self, turn: Turn) {
        let id = turn.id.clone();
        let mut offer = self.offer.subscribe();
        self.offer.send_replace(Some(turn));
        let _ = offer
            .wait_for(|offered| offered.as_ref().is_none_or(|turn| turn.id != id))
            .await;
    }

    /// The module called from the session `session`.
    pub fn called(&self, session: &str) {
        self.session.send_if_modified(|known| {
            let changed = known.as_deref() != Some(session);
            if changed {
                *known = Some(session.to_owned());
            }
            changed
        });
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
            if matches {
                *offered = None;
            }
            matches
        });
    }

    /// Take the turn on offer off offer, unacknowledged.
    pub fn withdraw(&self) {
        self.offer
            .send_if_modified(|offered| offered.take().is_some());
    }

    /// The session the module runs in, waiting for it to say until
    /// `FIRST_CALL` after the server started.
    pub async fn session(&self) -> Option<String> {
        let mut session = self.session.subscribe();
        let by = self.started + FIRST_CALL;
        let said = tokio::time::timeout_at(by, session.wait_for(Option::is_some)).await;
        said.ok()?.ok()?.clone()
    }

    /// The session the module last said it runs in, if it said yet.
    pub fn current_session(&self) -> Option<String> {
        self.session.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn turn(id: &str) -> Turn {
        Turn {
            id: id.into(),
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

    #[tokio::test(start_paused = true)]
    async fn a_withdrawn_turn_is_no_longer_offered() {
        let inbox = Arc::new(Inbox::new());
        let delivering = tokio::spawn({
            let inbox = inbox.clone();
            async move { inbox.deliver(turn("t1")).await }
        });
        tokio::task::yield_now().await;
        assert!(inbox.next(Duration::ZERO).await.is_some());
        inbox.withdraw();
        delivering.await.unwrap();
        assert_eq!(inbox.next(Duration::ZERO).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_module_that_never_says_its_session_is_noticed_after_the_first_call_window() {
        let inbox = Inbox::new();
        let started = Instant::now();
        assert_eq!(inbox.session().await, None);
        assert_eq!(started.elapsed(), FIRST_CALL);
        inbox.called("s-a");
        assert_eq!(inbox.session().await.as_deref(), Some("s-a"));
    }
}
