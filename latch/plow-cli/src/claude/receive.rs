//! Once this server holds its folder's lock, hands the session each new
//! inbound message of every chat, in order, one at a time, remembering it
//! once the plugin acknowledged it. Outbound messages are remembered
//! without a turn. A reaction someone adds is a turn too, not remembered.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use super::inbox::{Inbox, Turn};
use super::receiving::Receiving;
use super::render::{self, File};
use super::source::{History, Message, Source};
use crate::failure::Failure;

/// After a source fails, how long until it is asked again.
const RETRY: Duration = Duration::from_secs(5);
/// An agent made longer ago than this may have received elsewhere, so its
/// first session here starts from now.
const NEW: SignedDuration = SignedDuration::from_hours(24);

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
        // Every message a new agent was sent is unread; an older one's are
        // history, read with read_chat.
        let now = Timestamp::now();
        let since = (agent.created_at)
            .filter(|made| now.duration_since(*made) < NEW)
            .unwrap_or(now);
        until_ok(|| async {
            let chats = source.chats().await?;
            receiving.begin(chats.into_iter().map(|chat| chat.uid).collect(), since)
        })
        .await;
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
        let chats = match source.chats().await {
            Ok(chats) => chats,
            Err(_) => {
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        for chat in &chats {
            let mark = receiving.mark(&chat.uid);
            let Ok(Some(unread)) = source.unread(&chat.uid, &mark).await else {
                continue;
            };
            let saw = |uids: Vec<String>| {
                until_ok(move || std::future::ready(receiving.saw(&chat.uid, &uids)))
            };
            // Before any message: from here on, what isn't remembered is new.
            if mark.history != History::Known {
                saw(unread.history).await;
            }
            for message in unread.messages {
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
                // Nothing later is offered until this is kept: the plugin
                // knows only the last turn it took.
                saw(vec![message.uid]).await;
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

/// What `attempt` gives once it succeeds, asked again after each failure.
async fn until_ok<T, F: Future<Output = Result<T, Failure>>>(mut attempt: impl FnMut() -> F) -> T {
    loop {
        match attempt().await {
            Ok(value) => return value,
            Err(_) => tokio::time::sleep(RETRY).await,
        }
    }
}
