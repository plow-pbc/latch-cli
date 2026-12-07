//! Where a session's chat messages come from. Plow chat's client plugs in
//! here; until it does, builds with the `test-source` feature read chats
//! from local files.

use crate::failure::Failure;

/// One chat message, as a session is handed it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Message {
    pub id: String,
    pub sender: String,
    pub text: String,
}

pub trait Source: Send + Sync + 'static {
    /// The chat's messages after `cursor`, oldest first; all of them when
    /// there is no cursor yet.
    fn after(
        &self,
        chat: &str,
        cursor: Option<&str>,
    ) -> impl Future<Output = Result<Vec<Message>, Failure>> + Send;

    /// The id of the chat's newest message, where a first join starts.
    fn newest(&self, chat: &str) -> impl Future<Output = Result<Option<String>, Failure>> + Send;

    /// Returns once something new may have arrived.
    fn changed(&self) -> impl Future<Output = ()> + Send;
}

/// The source `plow mcp claude` uses in this build: the chats folder
/// `PLOW_CHAT_SOURCE=dir:PATH` names.
#[cfg(feature = "test-source")]
pub fn configured() -> Result<dir::Dir, Failure> {
    let set = std::env::var("PLOW_CHAT_SOURCE").unwrap_or_default();
    match set.strip_prefix("dir:") {
        Some(path) if !path.is_empty() => Ok(dir::Dir(path.into())),
        _ => Err(Failure::new(
            crate::failure::NO_CHAT_SOURCE,
            "This test build reads chats from PLOW_CHAT_SOURCE=dir:PATH, which isn't set.",
        )),
    }
}

/// The source `plow mcp claude` uses in this build: none yet.
#[cfg(not(feature = "test-source"))]
pub fn configured() -> Result<Unwired, Failure> {
    Ok(Unwired)
}

/// No chat source: Plow chat's client isn't wired in yet.
#[cfg(not(feature = "test-source"))]
pub struct Unwired;

#[cfg(not(feature = "test-source"))]
impl Source for Unwired {
    async fn after(&self, _: &str, _: Option<&str>) -> Result<Vec<Message>, Failure> {
        Err(unwired())
    }

    async fn newest(&self, _: &str) -> Result<Option<String>, Failure> {
        Err(unwired())
    }

    async fn changed(&self) {
        std::future::pending().await
    }
}

#[cfg(not(feature = "test-source"))]
fn unwired() -> Failure {
    Failure::new(
        crate::failure::NO_CHAT_SOURCE,
        "This plow can't read Plow chat yet.",
    )
}

#[cfg(any(test, feature = "test-source"))]
pub mod dir {
    //! Chats as files: `PLOW_CHAT_SOURCE=dir:PATH` holds `<chat>.jsonl`,
    //! one `{"id","sender","text"}` message a line, oldest first. Sending
    //! is appending a line.

    use std::path::PathBuf;
    use std::time::Duration;

    use super::{Message, Source};
    use crate::failure::{FAILED, Failure, USAGE};

    pub struct Dir(pub PathBuf);

    impl Dir {
        fn read(&self, chat: &str) -> Result<Vec<Message>, Failure> {
            let named = !chat.is_empty()
                && chat
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
            if !named {
                return Err(Failure::new(USAGE, format!("No chat is named {chat:?}.")));
            }
            let path = self.0.join(format!("{chat}.jsonl"));
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(broken(&path, e.to_string())),
            };
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).map_err(|e| broken(&path, e.to_string())))
                .collect()
        }
    }

    fn broken(path: &std::path::Path, cause: String) -> Failure {
        Failure::new(FAILED, format!("Can't read {}.", path.display())).detail("cause", cause)
    }

    impl Source for Dir {
        async fn after(&self, chat: &str, cursor: Option<&str>) -> Result<Vec<Message>, Failure> {
            let mut messages = self.read(chat)?;
            if let Some(at) = cursor.and_then(|cursor| messages.iter().position(|m| m.id == cursor))
            {
                messages.drain(..=at);
            }
            Ok(messages)
        }

        async fn newest(&self, chat: &str) -> Result<Option<String>, Failure> {
            Ok(self.read(chat)?.pop().map(|m| m.id))
        }

        async fn changed(&self) {
            tokio::time::sleep(Duration::from_millis(300)).await
        }
    }
}
