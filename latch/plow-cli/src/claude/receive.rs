//! Once this server holds its folder's lock, hands the session every chat's
//! new inbound messages, those waiting in a chat as one turn, in order,
//! moving the chat's cursor once the plugin acknowledged it. Outbound
//! messages move the cursor without a turn. A reaction someone adds is a
//! turn too, past the cursor.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::inbox::{Inbox, Turn};
use super::receiving::Receiving;
use super::render::{self, File};
use super::source::{Began, Message, Source};
use crate::failure::Failure;

/// After a source fails, how long until it is asked again.
const RETRY: Duration = Duration::from_secs(5);

pub async fn run(
    source: Arc<impl Source>,
    receiving: Arc<Receiving>,
    inbox: Arc<Inbox>,
    folder: &Path,
    taken: Option<String>,
) {
    let agent = until_ok(|| source.agent()).await;
    let Ok(fresh) = receiving.take(folder, source.base(), &agent.uid) else {
        return;
    };
    // When it was made, if the agent never received in this folder.
    let made = receiving
        .cursors()
        .is_empty()
        .then_some(agent.created_at)
        .flatten();
    // Once kept, a record knows every chat there was: a chat it lacks came
    // later, while no one received or before a waiting turn was taken, and
    // is delivered from its first message.
    if fresh {
        until_ok(|| start_cursors(&*source, &receiving)).await;
    }
    tokio::join!(source.watch(), async {
        if let Some(taken) = &taken {
            until_ok(|| std::future::ready(keep(&receiving, taken))).await;
        }
        deliver(&*source, &receiving, &inbox, made).await
    });
}

/// The new messages of every chat, as they come, after a note whenever
/// receiving begins. `made`: when the agent, new here, was made.
async fn deliver(
    source: &impl Source,
    receiving: &Receiving,
    inbox: &Inbox,
    made: Option<jiff::Timestamp>,
) {
    let mut reactions = Vec::new();
    loop {
        tell(source, inbox, made).await;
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
            let handed = cursors.get(&chat.uid).map_or(&[][..], Vec::as_slice);
            let Ok(messages) = source.after(&chat.uid, handed).await else {
                continue;
            };
            if messages.is_empty() {
                continue;
            }
            let uids: Vec<String> = messages.iter().map(|m| m.uid.clone()).collect();
            let mut waiting = Vec::new();
            for message in messages {
                if message.direction == "inbound" {
                    let files = save(source, &message, &receiving.files).await;
                    waiting.push((message, files));
                }
            }
            if !waiting.is_empty() {
                // Every message it passes, so the next server knows what
                // was taken, and not what arrived among them since.
                let id = format!("{}/{}", chat.uid, uids.join(","));
                tell(source, inbox, made).await;
                let text = render::prompt(&waiting, chat, jiff::Timestamp::now());
                let last_inbound = waiting
                    .last()
                    .map(|(m, _)| (chat.uid.clone(), m.uid.clone()));
                inbox
                    .deliver(Turn {
                        id,
                        text,
                        last_inbound,
                    })
                    .await;
            }
            // Nothing later is offered until the cursor is kept: the
            // plugin knows only the last turn it took.
            until_ok(|| std::future::ready(receiving.advance(&chat.uid, &uids))).await;
        }
        // After the messages, so a reaction comes after the one it is on.
        for (event, message) in reactions.drain(..) {
            let Some(chat) = chats.iter().find(|chat| chat.uid == message.chat_uid) else {
                continue;
            };
            let id = format!("{}/{}/{event}", message.chat_uid, message.uid);
            let text = render::prompt(&[(message, Vec::new())], chat, jiff::Timestamp::now());
            tell(source, inbox, made).await;
            inbox
                .deliver(Turn {
                    id,
                    text,
                    last_inbound: None,
                })
                .await;
        }
        source.changed().await;
    }
}

/// Keeps the cursor of `taken`, a turn the session took from a server that
/// ended before keeping it: what came since is then a turn without it.
fn keep(receiving: &Receiving, taken: &str) -> Result<(), Failure> {
    match taken.split_once('/') {
        // A reaction's turn has its event after another `/`.
        Some((chat, uids)) if !uids.contains('/') => {
            let uids: Vec<String> = uids.split(',').map(str::to_owned).collect();
            receiving.advance(chat, &uids)
        }
        _ => Ok(()),
    }
}

/// The note that receiving began, if it did since last told: ahead of the
/// next turn, so a text it may have missed never comes before it. The start
/// is timed now, once the cursors are kept.
async fn tell(source: &impl Source, inbox: &Inbox, made: Option<jiff::Timestamp>) {
    let (at, stopped) = match source.began() {
        None => return,
        Some(Began::Start) => (jiff::Timestamp::now(), None),
        Some(Began::Again { at, heard }) => (at, Some(heard)),
    };
    let (id, text) = (format!("plow/began/{at}"), render::began(at, stopped, made));
    inbox
        .deliver(Turn {
            id,
            text,
            last_inbound: None,
        })
        .await;
}

/// Each file on `message`, saved in `folder`, or why it couldn't be: the
/// turn is handed over either way.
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

/// The first time the agent receives here, each chat starts after its newest
/// message: what came before is history, read with read_chat.
async fn start_cursors(source: &impl Source, receiving: &Receiving) -> Result<(), Failure> {
    let mut cursors = std::collections::BTreeMap::new();
    for chat in source.chats().await? {
        let newest = source.newest(&chat.uid).await?;
        cursors.insert(chat.uid, newest.into_iter().collect());
    }
    receiving.begin(cursors)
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
