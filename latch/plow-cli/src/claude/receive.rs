//! Once this server holds its folder's lock, hands the session each new
//! inbound message of every chat, in order, one at a time, moving the chat's
//! cursor once the plugin acknowledged it. Outbound messages move the
//! cursor without a turn. A reaction someone adds is a turn too, past
//! the cursor.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::inbox::{Inbox, Turn};
use super::receiving::Receiving;
use super::render::{self, File};
use super::source::{Message, Source};
use crate::failure::Failure;

/// After a source fails, how long until it is asked again.
const RETRY: Duration = Duration::from_secs(5);

pub async fn run(
    source: Arc<impl Source>,
    receiving: Arc<Receiving>,
    inbox: Arc<Inbox>,
    folder: &Path,
) {
    let agent = until_ok(|| source.agent()).await;
    let Ok(fresh) = receiving.take(folder, source.base(), &agent.uid) else {
        return;
    };
    // Once kept, a record knows every chat there was: a chat it lacks came
    // later, while no one received or before a waiting turn was taken, and
    // is delivered from its first message.
    if fresh {
        start_cursors(&*source, &receiving).await;
    }
    tokio::join!(source.watch(), deliver(&*source, &receiving, &inbox));
}

/// Each new message of every chat, as it comes.
async fn deliver(source: &impl Source, receiving: &Receiving, inbox: &Inbox) {
    let mut reactions = Vec::new();
    loop {
        // Taken before the chats are, so each reaction's chat is among them,
        // and kept until they are.
        reactions.extend(source.reactions().await);
        let cursors = receiving.cursors();
        let chats = match source.chats().await {
            Ok(chats) => chats,
            Err(_) => {
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        for chat in &chats {
            let cursor = cursors.get(&chat.uid).cloned().flatten();
            let Ok(messages) = source.after(&chat.uid, cursor.as_deref()).await else {
                continue;
            };
            for message in messages {
                if message.direction == "inbound" {
                    let files = save(source, &message, &receiving.files).await;
                    // The message's own identity, so a turn offered again,
                    // by this server or the next, is known as taken.
                    let turn = Turn {
                        id: format!("{}/{}", message.chat_uid, message.uid),
                        text: render::prompt(&message, chat, &files),
                    };
                    inbox.deliver(turn).await;
                }
                // Nothing later is offered until the cursor is kept: the
                // plugin knows only the last turn it took.
                until_ok(|| std::future::ready(receiving.advance(&chat.uid, &message.uid))).await;
            }
        }
        // After the messages, so a reaction comes after the one it is on.
        for (event, message) in reactions.drain(..) {
            let Some(chat) = chats.iter().find(|chat| chat.uid == message.chat_uid) else {
                continue;
            };
            let id = format!("{}/{}/{event}", message.chat_uid, message.uid);
            let text = render::prompt(&message, chat, &[]);
            inbox.deliver(Turn { id, text }).await;
        }
        source.changed().await;
    }
}

/// Each file on `message`, saved in `folder`, or why it couldn't be: the
/// turn is handed over either way. Each is downloaded by a link read now:
/// Plow's links last five minutes, and the message may have waited longer
/// for its turn.
async fn save(source: &impl Source, message: &Message, folder: &Path) -> Vec<File> {
    let mut files = Vec::new();
    for attachment in &message.attachments {
        let uid = attachment["uid"].as_str().unwrap_or_default();
        let saved = match source.client().await {
            Ok(client) => client.download(&message.chat_uid, uid, folder).await,
            Err(failure) => Err(failure),
        };
        files.push(match saved {
            Ok(downloaded) => File::Saved(downloaded.path),
            Err(failure) => File::Unsaved {
                uid: uid.to_owned(),
                why: failure.message,
            },
        });
    }
    files
}

/// The first time the agent receives here, each chat there is now starts
/// after its newest message: what came before is history, read with
/// read_chat. A chat that appears later is new, delivered from its first
/// message. A newest message, once read, is kept across retries.
async fn start_cursors(source: &impl Source, receiving: &Receiving) {
    let mut cursors = std::collections::BTreeMap::new();
    let listed = until_ok(|| source.chats()).await;
    let mut unread: Vec<String> = listed.into_iter().map(|chat| chat.uid).collect();
    while !unread.is_empty() {
        let mut failed = Vec::new();
        for uid in unread {
            match source.newest(&uid).await {
                Ok(newest) => {
                    cursors.insert(uid, newest);
                }
                Err(_) => failed.push(uid),
            }
        }
        if failed.is_empty() {
            break;
        }
        tokio::time::sleep(RETRY).await;
        // A chat gone meanwhile has nothing to deliver.
        let listed = until_ok(|| source.chats()).await;
        unread = failed
            .into_iter()
            .filter(|uid| listed.iter().any(|chat| &chat.uid == uid))
            .collect();
    }
    until_ok(|| std::future::ready(receiving.begin(cursors.clone()))).await;
}

/// What `attempt` gives once it succeeds, asked again after each failure.
async fn until_ok<T, F: Future<Output = Result<T, Failure>>>(mut attempt: impl FnMut() -> F) -> T {
    loop {
        match attempt().await {
            Ok(value) => return value,
            Err(_) => tokio::time::sleep(RETRY).await,
        }
    }
}
