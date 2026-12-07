//! Hands the session each new message of the chats it joined, in order, one
//! at a time, moving a chat's cursor once the plugin acknowledged it.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::inbox::{Inbox, Turn};
use super::render;
use super::sessions::Joined;
use super::source::Source;

/// After a source fails, how long until it is asked again.
const RETRY: Duration = Duration::from_secs(5);

pub async fn run(source: Arc<impl Source>, joined: Arc<Joined>, inbox: Arc<Inbox>) {
    // This process's part of each turn id, so a restarted server never
    // hands out an id the plugin already saw.
    let boot = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let boot = format!("{boot:x}-{}", std::process::id());
    let mut sent = 0u64;
    loop {
        for (chat, cursor) in joined.chats() {
            let messages = match source.after(&chat, cursor.as_deref()).await {
                Ok(messages) => messages,
                Err(_) => {
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            };
            for message in messages {
                if !joined.has(&chat) {
                    break;
                }
                sent += 1;
                let turn = Turn {
                    id: format!("{boot}-{sent}"),
                    text: render::prompt(&chat, &message),
                    chat: chat.clone(),
                };
                inbox.deliver(turn).await;
                // A chat left meanwhile withdrew its turn and forgot its
                // cursor. A record that can't be written keeps the cursor
                // in memory; the next join or leave says it failed.
                let _ = joined.advance(&chat, &message.id);
            }
        }
        source.changed().await;
    }
}
