//! While this server holds the agent's claim, hands the session each new
//! inbound message of every chat, in order, one at a time, moving the chat's
//! cursor once the plugin acknowledged it. Outbound messages move the cursor
//! without a turn.

use std::sync::Arc;
use std::time::Duration;

use super::inbox::{Inbox, Turn};
use super::receiving::Receiving;
use super::render;
use super::source::Source;

/// After a source fails, how long until it is asked again.
const RETRY: Duration = Duration::from_secs(5);

pub async fn run(source: Arc<impl Source>, receiving: Arc<Receiving>, inbox: Arc<Inbox>) {
    loop {
        // The session that held the claim when its server ended takes it
        // back once its plugin says it runs here again (`claude --resume`).
        if !receiving.holding()
            && let (Some(session), Ok(agent)) = (inbox.current_session(), source.agent().await)
        {
            receiving.take_back(source.base(), &agent.uid, &session);
        }
        let Some(cursors) = receiving.cursors() else {
            source.changed().await;
            continue;
        };
        let chats = match source.chats().await {
            Ok(chats) => chats,
            Err(_) => {
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        // A chat that appeared while receiving is delivered from its first
        // message, by this holder or, kept with no cursor, by the next.
        for chat in chats.iter().filter(|chat| !cursors.contains_key(*chat)) {
            let _ = receiving.advance(chat, None);
        }
        'chats: for chat in chats {
            let cursor = cursors.get(&chat).cloned().flatten();
            let Ok(messages) = source.after(&chat, cursor.as_deref()).await else {
                continue;
            };
            for message in messages {
                if message.direction == "inbound" {
                    // The message's own identity, so a turn offered again,
                    // by this server or a restarted one, is known as taken.
                    let turn = Turn {
                        id: format!("{}/{}", message.chat_uid, message.uid),
                        text: render::prompt(&message),
                    };
                    inbox.deliver(turn).await;
                }
                // Stopped receiving meanwhile: the turn was withdrawn, not
                // acknowledged, and it and every later message are the next
                // holder's.
                if !receiving.holding() {
                    break 'chats;
                }
                // A cursor that can't be written isn't moved: the batch ends,
                // and its message is offered again before any later one, so
                // the plugin, knowing its id, only acknowledges it.
                if receiving.advance(&chat, Some(&message.uid)).is_err() {
                    break 'chats;
                }
            }
        }
        source.changed().await;
    }
}
