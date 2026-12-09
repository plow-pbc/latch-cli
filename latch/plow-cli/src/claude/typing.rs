//! The agent's typing indicator in the chat it is answering: shown when the
//! agent says it is about to reply there, held up while the turn runs, and
//! cleared by its send, its reaction, the turn's end or a turn for another
//! chat. The agent never has to clear it.
//!
//! Plow's indicator lapses after about 90 seconds unless started again, and
//! a send clears it. It is shown in one chat at a time. Each call to Plow is a courtesy: one that
//! fails or hangs is dropped, and nothing waits on it but the next.

use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;

/// How often a shown indicator is started again, inside Plow's ~90 seconds.
const REFRESH: Duration = Duration::from_secs(60);
/// The longest a turn holds the indicator up without a send or its end.
const HOLD: Duration = Duration::from_secs(10 * 60);
/// How long one call to Plow may take before it is dropped.
const WITHIN: Duration = Duration::from_secs(5);

#[derive(Debug)]
enum Said {
    /// The agent is about to reply in this chat.
    Started(String),
    /// The agent sent a message to this chat.
    Sent(String),
    /// The agent reacted to a message of this chat.
    Reacted(String),
    /// A turn for a message of this chat was handed to the session.
    Handed(String),
    /// The session's turn ended.
    Idle,
}

pub struct Typing {
    said: mpsc::UnboundedSender<Said>,
    heard: Mutex<Option<mpsc::UnboundedReceiver<Said>>>,
}

impl Typing {
    pub fn new() -> Typing {
        let (said, heard) = mpsc::unbounded_channel();
        Typing {
            said,
            heard: Mutex::new(Some(heard)),
        }
    }

    pub fn started(&self, chat: &str) {
        let _ = self.said.send(Said::Started(chat.into()));
    }

    pub fn sent(&self, chat: &str) {
        let _ = self.said.send(Said::Sent(chat.into()));
    }

    pub fn reacted(&self, chat: &str) {
        let _ = self.said.send(Said::Reacted(chat.into()));
    }

    pub fn handed(&self, chat: &str) {
        let _ = self.said.send(Said::Handed(chat.into()));
    }

    pub fn idle(&self) {
        let _ = self.said.send(Said::Idle);
    }

    /// Shows and clears the indicator as told, through `call(chat, action)`
    /// with `action` `start` or `stop`, one call at a time and in order.
    /// Runs once, while this server receives.
    pub async fn run<F, Fut>(&self, call: F)
    where
        F: Fn(String, &'static str) -> Fut,
        Fut: Future<Output = ()>,
    {
        let Some(mut heard) = self.heard.lock().unwrap().take() else {
            return;
        };
        let post = |chat: &str, action| {
            let call = call(chat.to_owned(), action);
            async move {
                let _ = tokio::time::timeout(WITHIN, call).await;
            }
        };
        // The chat it is shown in, and since when.
        let mut shown: Option<(String, Instant)> = None;
        let mut refresh = Instant::now() + REFRESH;
        loop {
            let said = tokio::select! {
                said = heard.recv() => match said {
                    Some(said) => Some(said),
                    None => return,
                },
                () = tokio::time::sleep_until(refresh), if shown.is_some() => None,
            };
            match said {
                Some(Said::Started(chat)) => {
                    if let Some((last, _)) = shown.take().filter(|(last, _)| *last != chat) {
                        post(&last, "stop").await;
                    }
                    post(&chat, "start").await;
                    shown = Some((chat, Instant::now()));
                    refresh = Instant::now() + REFRESH;
                }
                // The send cleared it.
                Some(Said::Sent(chat)) => {
                    shown.take_if(|(last, _)| *last == chat);
                }
                Some(Said::Reacted(chat)) => {
                    if let Some((last, _)) = shown.take_if(|(last, _)| *last == chat) {
                        post(&last, "stop").await;
                    }
                }
                Some(Said::Handed(chat)) => {
                    if let Some((last, _)) = shown.take_if(|(last, _)| *last != chat) {
                        post(&last, "stop").await;
                    }
                }
                Some(Said::Idle) => {
                    if let Some((last, _)) = shown.take() {
                        post(&last, "stop").await;
                    }
                }
                // Past the hold, it lapses on its own.
                None => {
                    shown.take_if(|(_, since)| since.elapsed() >= HOLD);
                    if let Some((chat, _)) = &shown {
                        post(chat, "start").await;
                    }
                    refresh = Instant::now() + REFRESH;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    type Calls = Arc<Mutex<Vec<(u64, String, &'static str)>>>;

    /// The indicator run with each call recorded as (seconds since the
    /// start, chat, action); a call to `hung` never answers.
    fn running(hung: &'static str) -> (Arc<Typing>, Calls) {
        let typing = Arc::new(Typing::new());
        let calls = Calls::default();
        let start = Instant::now();
        tokio::spawn({
            let (typing, calls) = (typing.clone(), calls.clone());
            async move {
                let call = |chat: String, action| {
                    let at = (Instant::now() - start).as_secs();
                    let hangs = chat == hung;
                    calls.lock().unwrap().push((at, chat, action));
                    async move {
                        if hangs {
                            std::future::pending::<()>().await;
                        }
                    }
                };
                typing.run(call).await
            }
        });
        (typing, calls)
    }

    fn seen(calls: &Calls) -> Vec<(u64, String, &'static str)> {
        calls.lock().unwrap().clone()
    }

    async fn wait(seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_holds_the_indicator_up_for_ten_minutes_at_most() {
        let (typing, calls) = running("");
        typing.started("cht_a");
        wait(15 * 60).await;
        let starts: Vec<u64> = seen(&calls).iter().map(|(at, _, _)| *at).collect();
        assert_eq!(starts, (0..10).map(|n| n * 60).collect::<Vec<_>>());
        assert!(
            seen(&calls)
                .iter()
                .all(|(_, chat, action)| chat == "cht_a" && *action == "start")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_send_to_its_chat_lets_it_lapse() {
        let (typing, calls) = running("");
        typing.started("cht_a");
        wait(1).await;
        // A send elsewhere changes nothing.
        typing.sent("cht_b");
        wait(70).await;
        typing.sent("cht_a");
        wait(5 * 60).await;
        let expected = [(0, "cht_a", "start"), (60, "cht_a", "start")];
        let expected: Vec<_> = expected
            .map(|(at, chat, action)| (at, chat.into(), action))
            .into();
        assert_eq!(seen(&calls), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn another_chats_turn_and_the_turns_end_clear_it() {
        let (typing, calls) = running("");
        typing.started("cht_a");
        wait(1).await;
        typing.started("cht_b");
        wait(1).await;
        typing.idle();
        wait(5 * 60).await;
        let expected = [
            (0, "cht_a", "start"),
            (1, "cht_a", "stop"),
            (1, "cht_b", "start"),
            (2, "cht_b", "stop"),
        ];
        let expected: Vec<_> = expected
            .map(|(at, chat, action)| (at, chat.into(), action))
            .into();
        assert_eq!(seen(&calls), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reaction_in_its_chat_and_a_turn_for_another_chat_clear_it() {
        let (typing, calls) = running("");
        typing.started("cht_a");
        wait(1).await;
        // A reaction elsewhere and a turn for its own chat change nothing.
        typing.reacted("cht_b");
        typing.handed("cht_a");
        wait(1).await;
        typing.reacted("cht_a");
        wait(1).await;
        typing.started("cht_b");
        wait(1).await;
        typing.handed("cht_a");
        wait(5 * 60).await;
        let expected = [
            (0, "cht_a", "start"),
            (2, "cht_a", "stop"),
            (3, "cht_b", "start"),
            (4, "cht_b", "stop"),
        ];
        let expected: Vec<_> = expected
            .map(|(at, chat, action)| (at, chat.into(), action))
            .into();
        assert_eq!(seen(&calls), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_hangs_is_dropped() {
        let (typing, calls) = running("cht_a");
        typing.started("cht_a");
        typing.idle();
        typing.started("cht_b");
        wait(15).await;
        let expected = [
            (0, "cht_a", "start"),
            (5, "cht_a", "stop"),
            (10, "cht_b", "start"),
        ];
        let expected: Vec<_> = expected
            .map(|(at, chat, action)| (at, chat.into(), action))
            .into();
        assert_eq!(seen(&calls)[..3], expected);
    }
}
