//! The chats a session joined, each with its cursor: the id of the last
//! message the session was handed, or none while the chat had none. Kept in
//! `<home>/claude/sessions/<CLAUDE_CODE_SESSION_ID>.json`, so the session
//! keeps receiving after `claude --resume`; a session Claude Code doesn't
//! name keeps them in memory only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::failure::{FAILED, Failure};

pub type Cursor = Option<String>;

#[derive(Default, Serialize, Deserialize)]
struct Record {
    chats: BTreeMap<String, Cursor>,
}

pub struct Joined {
    file: Option<PathBuf>,
    record: Mutex<Record>,
}

impl Joined {
    /// The chats the session `session` joined, from its record under
    /// `home`; none for a session that has none.
    pub fn load(home: &Path, session: Option<&str>) -> Result<Joined, Failure> {
        let file = session
            .filter(|id| {
                !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
            .map(|id| {
                home.join("claude")
                    .join("sessions")
                    .join(format!("{id}.json"))
            });
        let record = match &file {
            Some(file) => match std::fs::read(file) {
                Ok(bytes) => {
                    serde_json::from_slice(&bytes).map_err(|e| broken(file, e.to_string()))?
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Record::default(),
                Err(e) => return Err(broken(file, e.to_string())),
            },
            None => Record::default(),
        };
        Ok(Joined {
            file,
            record: Mutex::new(record),
        })
    }

    pub fn chats(&self) -> Vec<(String, Cursor)> {
        let record = self.record.lock().unwrap();
        record
            .chats
            .iter()
            .map(|(chat, cursor)| (chat.clone(), cursor.clone()))
            .collect()
    }

    pub fn has(&self, chat: &str) -> bool {
        self.record.lock().unwrap().chats.contains_key(chat)
    }

    /// Join `chat` at `cursor`; a chat already joined keeps its own.
    pub fn join(&self, chat: &str, cursor: Cursor) -> Result<(), Failure> {
        self.change(|record| {
            record.chats.entry(chat.to_owned()).or_insert(cursor);
        })
    }

    pub fn leave(&self, chat: &str) -> Result<(), Failure> {
        self.change(|record| {
            record.chats.remove(chat);
        })
    }

    /// Move `chat`'s cursor to `id`, if the session still has the chat.
    pub fn advance(&self, chat: &str, id: &str) -> Result<(), Failure> {
        self.change(|record| {
            if let Some(cursor) = record.chats.get_mut(chat) {
                *cursor = Some(id.to_owned());
            }
        })
    }

    fn change(&self, change: impl FnOnce(&mut Record)) -> Result<(), Failure> {
        let mut record = self.record.lock().unwrap();
        change(&mut record);
        let Some(file) = &self.file else {
            return Ok(());
        };
        // Written whole, then renamed over the old record.
        let part = file.with_extension("json.part");
        let bytes = serde_json::to_vec(&*record).expect("a record is JSON");
        std::fs::create_dir_all(file.parent().expect("a record is in a folder"))
            .and_then(|()| std::fs::write(&part, bytes))
            .and_then(|()| std::fs::rename(&part, file))
            .map_err(|e| broken(file, e.to_string()))
    }
}

fn broken(file: &Path, cause: String) -> Failure {
    Failure::new(
        FAILED,
        format!("Can't keep this session's chats in {}.", file.display()),
    )
    .detail("cause", cause)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resumed_session_keeps_its_chats_and_cursors_and_another_has_none() {
        let home = tempfile::tempdir().unwrap();
        let first = Joined::load(home.path(), Some("s-1")).unwrap();
        first.join("a", None).unwrap();
        first.join("b", Some("m3".into())).unwrap();
        first.advance("a", "m1").unwrap();
        first.join("a", None).unwrap();
        first.leave("b").unwrap();
        first.advance("b", "m4").unwrap();

        let resumed = Joined::load(home.path(), Some("s-1")).unwrap();
        assert_eq!(resumed.chats(), [("a".to_owned(), Some("m1".to_owned()))]);
        assert!(
            Joined::load(home.path(), Some("s-2"))
                .unwrap()
                .chats()
                .is_empty()
        );
    }

    #[test]
    fn a_session_without_a_usable_id_keeps_nothing_on_disk() {
        let home = tempfile::tempdir().unwrap();
        for id in [None, Some(""), Some("../x")] {
            let joined = Joined::load(home.path(), id).unwrap();
            joined.join("a", None).unwrap();
        }
        assert!(!home.path().join("claude").exists());
    }
}
