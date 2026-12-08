//! Where the agent's chats and their messages come from. Plow chat's client
//! plugs in here; until it does, builds with the `test-source` feature read
//! chats from local files.

use serde::Deserialize;

use crate::failure::Failure;

/// The agent whose chats these are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub uid: String,
    pub name: String,
}

/// Plow's message record, as much of it as delivery reads.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Message {
    pub uid: String,
    pub chat_uid: String,
    /// `inbound` or `outbound`.
    pub direction: String,
    pub body: String,
    pub sender: Sender,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Sender {
    /// `member`, `agent` or `system`.
    #[serde(rename = "type")]
    pub kind: String,
    /// A member's role in the chat, such as `owner`.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

pub trait Source: Send + Sync + 'static {
    /// The API base the agent is reached through, part of what receiving is
    /// kept under.
    fn base(&self) -> &str;

    fn agent(&self) -> impl Future<Output = Result<Agent, Failure>> + Send;

    /// The ids of the agent's chats.
    fn chats(&self) -> impl Future<Output = Result<Vec<String>, Failure>> + Send;

    /// The chat's messages after `cursor`, oldest first; all of them when
    /// there is no cursor.
    fn after(
        &self,
        chat: &str,
        cursor: Option<&str>,
    ) -> impl Future<Output = Result<Vec<Message>, Failure>> + Send;

    /// The id of the chat's newest message.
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
        Some(path) if !path.is_empty() => Ok(dir::Dir::new(path.into())),
        _ => Err(Failure::new(
            crate::failure::NOT_CONFIGURED,
            "This test build reads chats from PLOW_CHAT_SOURCE=dir:PATH, which isn't set.".into(),
        )),
    }
}

/// The source `plow mcp claude` uses in this build: none yet.
#[cfg(not(feature = "test-source"))]
pub fn configured() -> Result<Unwired, Failure> {
    Ok(Unwired)
}

/// No source: Plow chat's client isn't wired in yet.
#[cfg(not(feature = "test-source"))]
pub struct Unwired;

#[cfg(not(feature = "test-source"))]
impl Source for Unwired {
    fn base(&self) -> &str {
        ""
    }

    async fn agent(&self) -> Result<Agent, Failure> {
        Err(unwired())
    }

    async fn chats(&self) -> Result<Vec<String>, Failure> {
        Err(unwired())
    }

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
        crate::failure::NOT_CONFIGURED,
        "This plow can't reach Plow chat yet.".into(),
    )
}

#[cfg(any(test, feature = "test-source"))]
pub mod dir {
    //! The agent `agt_test`'s chats as files: each `<chat>.jsonl` in the
    //! folder holds the chat's Plow message records, one a line, oldest
    //! first. A message arrives by appending its line.

    use std::path::PathBuf;
    use std::time::Duration;

    use super::{Agent, Message, Source};
    use crate::failure::{FAILED, Failure};

    pub struct Dir {
        folder: PathBuf,
        base: String,
    }

    impl Dir {
        pub fn new(folder: PathBuf) -> Dir {
            let base = format!("dir:{}", folder.display());
            Dir { folder, base }
        }

        fn read(&self, chat: &str) -> Result<Vec<Message>, Failure> {
            let path = self.folder.join(format!("{chat}.jsonl"));
            let text = std::fs::read_to_string(&path).map_err(|e| broken(&path, e))?;
            (text.lines())
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).map_err(|e| broken(&path, e)))
                .collect()
        }
    }

    fn broken(path: &std::path::Path, cause: impl ToString) -> Failure {
        Failure::new(FAILED, format!("Can't read {}.", path.display()))
            .detail("cause", cause.to_string())
    }

    impl Source for Dir {
        fn base(&self) -> &str {
            &self.base
        }

        async fn agent(&self) -> Result<Agent, Failure> {
            Ok(Agent {
                uid: "agt_test".into(),
                name: "test".into(),
            })
        }

        async fn chats(&self) -> Result<Vec<String>, Failure> {
            let listed = std::fs::read_dir(&self.folder).map_err(|e| broken(&self.folder, e))?;
            let mut chats: Vec<String> = (listed.flatten())
                .filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    Some(name.strip_suffix(".jsonl")?.to_owned())
                })
                .collect();
            chats.sort();
            Ok(chats)
        }

        async fn after(&self, chat: &str, cursor: Option<&str>) -> Result<Vec<Message>, Failure> {
            let mut messages = self.read(chat)?;
            if let Some(at) =
                cursor.and_then(|cursor| messages.iter().position(|m| m.uid == cursor))
            {
                messages.drain(..=at);
            }
            Ok(messages)
        }

        async fn newest(&self, chat: &str) -> Result<Option<String>, Failure> {
            Ok(self.read(chat)?.pop().map(|m| m.uid))
        }

        async fn changed(&self) {
            tokio::time::sleep(Duration::from_millis(300)).await
        }
    }
}
