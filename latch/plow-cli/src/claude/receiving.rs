//! Which Claude Code session receives an agent's chats, and how far each
//! chat was handed over.
//!
//! The folder a session runs in is the agent's identity there. Each
//! (folder, API base, agent) has two files in `<home>/claude/receive/`,
//! named by a digest of the three: `<key>.lock` and `<key>.json`.
//!
//! The first `plow mcp claude` to start in a folder takes an exclusive OS
//! lock on `<key>.lock` and holds it for as long as its process runs; the OS
//! lets it go when the process ends, however it ends. That session receives
//! every chat of the agent; a server that finds the lock taken never
//! receives.
//!
//! `<key>.json` keeps each chat's cursor (the last messages handed over,
//! acknowledged), written only by the lock's holder: the next session to
//! take the lock carries on where the last one stopped.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::failure::{FAILED, FOLDER_IN_USE, Failure};

type Cursors = BTreeMap<String, Vec<String>>;

/// How many messages a chat's cursor keeps: two of Plow's largest pages, so
/// a message it forgot is older than those read again.
const KEPT: usize = 200;

#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// Each chat's cursor; empty for a chat to deliver from its first message.
    #[serde(deserialize_with = "cursors")]
    cursors: Cursors,
}

/// Each chat's cursor, also as the one message, or none, that plow kept
/// before: refusing those would stop every agent already receiving.
fn cursors<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Cursors, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Cursor {
        Messages(Vec<String>),
        Last(Option<String>),
    }
    let kept = BTreeMap::<String, Cursor>::deserialize(from)?;
    let messages = |cursor| match cursor {
        Cursor::Messages(messages) => messages,
        Cursor::Last(last) => last.into_iter().collect(),
    };
    Ok((kept.into_iter())
        .map(|(chat, cursor)| (chat, messages(cursor)))
        .collect())
}

/// The lock this server holds, and the agent's cursors.
struct Held {
    _lock: File,
    file: PathBuf,
    cursors: Cursors,
}

pub struct Receiving {
    home: PathBuf,
    /// Where the files of the messages it delivers are saved.
    pub files: PathBuf,
    held: Mutex<Option<Held>>,
    /// Why this server doesn't receive, once it knows it won't.
    refused: Mutex<Option<Failure>>,
    /// Whether it has tried the lock, taken or not.
    decided: tokio::sync::watch::Sender<bool>,
}

impl Receiving {
    pub fn new(home: &Path) -> Receiving {
        Receiving {
            home: home.join("claude").join("receive"),
            files: home.join("files"),
            held: Mutex::new(None),
            refused: Mutex::new(None),
            decided: tokio::sync::watch::Sender::new(false),
        }
    }

    /// Take the lock on the agent `agent`, reached at `base`, in `folder`,
    /// once: refused for this server's whole life when another live server
    /// holds it. Whether no record was kept before: this agent never
    /// received in this folder.
    pub fn take(&self, folder: &Path, base: &str, agent: &str) -> Result<bool, Failure> {
        let taken = self.try_take(folder, base, agent);
        if let Err(failure) = &taken {
            *self.refused.lock().unwrap() = Some(failure.clone());
        }
        self.decided.send_replace(true);
        taken
    }

    /// Once this server has tried the lock.
    pub async fn decided(&self) {
        let _ = self.decided.subscribe().wait_for(|decided| *decided).await;
    }

    fn try_take(&self, folder: &Path, base: &str, agent: &str) -> Result<bool, Failure> {
        let key = key(folder, base, agent);
        let path = self.home.join(format!("{key}.lock"));
        let mut lock = std::fs::create_dir_all(&self.home)
            .and_then(|()| {
                File::options()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(&path)
            })
            .map_err(|e| broken(&path, e))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(in_use()),
            Err(TryLockError::Error(e)) => return Err(broken(&path, e)),
        }
        // Who holds it, for `plow status`.
        let holder = json!({
            "folder": folder,
            "agent": {"uid": agent},
            "api_base": base,
            "pid": std::process::id(),
            "since": jiff::Timestamp::now().to_string(),
        });
        (lock.set_len(0))
            .and_then(|()| lock.write_all(holder.to_string().as_bytes()))
            .map_err(|e| broken(&path, e))?;
        let file = self.home.join(format!("{key}.json"));
        let record = read(&file)?;
        let fresh = record.is_none();
        *self.held.lock().unwrap() = Some(Held {
            _lock: lock,
            file,
            cursors: record.unwrap_or_default().cursors,
        });
        Ok(fresh)
    }

    /// Why this server doesn't receive, once it knows.
    pub fn refused(&self) -> Option<Failure> {
        self.refused.lock().unwrap().clone()
    }

    /// The chats' cursors; only once this server took the lock.
    pub fn cursors(&self) -> Cursors {
        let held = self.held.lock().unwrap();
        held.as_ref().expect("the lock taken").cursors.clone()
    }

    /// Keep `cursors` as the first record, whole, even with no chats.
    pub fn begin(&self, cursors: Cursors) -> Result<(), Failure> {
        let mut held = self.held.lock().unwrap();
        let held = held.as_mut().expect("the lock taken");
        let record = Record { cursors };
        write(&held.file, &record)?;
        held.cursors = record.cursors;
        Ok(())
    }

    /// Move `chat`'s cursor past `ids`. A cursor that can't be written stays
    /// where it was.
    pub fn advance(&self, chat: &str, ids: &[String]) -> Result<(), Failure> {
        let mut held = self.held.lock().unwrap();
        let held = held.as_mut().expect("the lock taken");
        let mut cursors = held.cursors.clone();
        let kept = cursors.entry(chat.into()).or_default();
        kept.extend_from_slice(ids);
        kept.drain(..kept.len().saturating_sub(KEPT));
        let record = Record { cursors };
        write(&held.file, &record)?;
        held.cursors = record.cursors;
        Ok(())
    }
}

fn in_use() -> Failure {
    Failure::new(
        FOLDER_IN_USE,
        "Another Claude Code session in this folder receives this agent's chats, so this one doesn't.".into(),
    )
    .next("Use that session, or end it and restart this one (/exit, then claude --resume).")
}

/// Keeps an empty record for the agent `agent` at `base` in `folder`,
/// unless one is kept: setup does, for an agent it just made, so the first
/// session there delivers each chat from its first message, and a reply to
/// the agent's greeting sent before that session is not taken as history.
/// The record kept, and its entry in each folder above it, are on disk when
/// this returns.
pub fn seed(home: &Path, folder: &Path, base: &str, agent: &str) -> Result<(), Failure> {
    let dir = home.join("claude").join("receive");
    let file = dir.join(format!("{}.json", key(folder, base, agent)));
    std::fs::create_dir_all(&dir).map_err(|e| broken(&dir, e))?;
    // Published whole, and never over a record a receiver already keeps.
    let bytes = serde_json::to_vec(&Record::default()).expect("a record is JSON");
    let staged = tempfile::NamedTempFile::new_in(&dir).and_then(|mut staged| {
        staged.write_all(&bytes)?;
        staged.as_file().sync_all()?;
        Ok(staged)
    });
    match staged
        .map_err(|e| broken(&file, e))?
        .persist_noclobber(&file)
    {
        Ok(_) => {}
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(broken(&file, e.error)),
    }
    File::open(&file)
        .and_then(|kept| kept.sync_all())
        .and_then(|()| crate::sync_dirs(&dir))
        .map_err(|e| broken(&file, e))
}

/// Who receives on this machine, for `plow status`: each lock a live
/// server holds, as its holder wrote it.
pub fn holders(home: &Path) -> Result<Vec<Value>, Failure> {
    let locks = home.join("claude").join("receive");
    let listed = match std::fs::read_dir(&locks) {
        Ok(listed) => listed,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(broken(&locks, e)),
    };
    let mut paths: Vec<PathBuf> = (listed.flatten())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lock"))
        .collect();
    paths.sort();
    let mut holders = Vec::new();
    // Looking never tries the lock: a server starting while status held it
    // even for an instant would be refused for its whole life. The holder's
    // process still running is what makes it live.
    for path in paths {
        let holder: Option<Value> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let pid = holder.as_ref().and_then(|holder| holder["pid"].as_i64());
        if pid.is_some_and(runs) {
            holders.extend(holder);
        }
    }
    Ok(holders)
}

/// Whether process `pid` still runs: signal 0 checks without sending; a
/// process of another user refuses it, but runs.
fn runs(pid: i64) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 delivers nothing.
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// The name of the files for `agent` at `base` in `folder`: distinct
/// folders, bases and agents never share one.
fn key(folder: &Path, base: &str, agent: &str) -> String {
    let identity = json!([folder, base, agent]).to_string();
    let digest = Sha256::digest(identity.as_bytes());
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn read(file: &Path) -> Result<Option<Record>, Failure> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| broken(file, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(broken(file, e)),
    }
}

/// Written whole, then renamed over the old record.
fn write(file: &Path, record: &Record) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(record).expect("a record is JSON");
    crate::replace_file(file, &bytes).map_err(|e| broken(file, e))
}

fn broken(file: &Path, cause: impl ToString) -> Failure {
    Failure::new(
        FAILED,
        format!("Can't keep who receives in {}.", file.display()),
    )
    .detail("cause", cause.to_string())
}

#[cfg(test)]
mod tests {

    use super::*;

    const BASE: &str = "https://api.plow.example/v1";

    #[test]
    fn each_folder_has_its_own_lock_and_cursors() {
        let home = tempfile::tempdir().unwrap();
        let here = Receiving::new(home.path());
        here.take(Path::new("/work/a"), BASE, "agt_1").unwrap();
        here.advance("c1", &["m1".into()]).unwrap();
        let there = Receiving::new(home.path());
        there.take(Path::new("/work/b"), BASE, "agt_1").unwrap();
        assert_eq!(there.cursors(), Cursors::new());

        // Folders whose names only differ where a file name can't are apart.
        let dotted = Receiving::new(home.path());
        dotted.take(Path::new("/work/a.b"), BASE, "agt_1").unwrap();
        let underscored = Receiving::new(home.path());
        underscored
            .take(Path::new("/work/a_b"), BASE, "agt_1")
            .unwrap();
    }

    #[test]
    fn a_cursor_kept_as_one_message_is_still_read() {
        let home = tempfile::tempdir().unwrap();
        let folder = Path::new("/work/a");
        seed(home.path(), folder, BASE, "agt_1").unwrap();
        let name = format!("claude/receive/{}.json", key(folder, BASE, "agt_1"));
        let kept = r#"{"cursors":{"c1":"m1","c2":null}}"#;
        std::fs::write(home.path().join(name), kept).unwrap();
        let receiving = Receiving::new(home.path());
        assert!(!receiving.take(folder, BASE, "agt_1").unwrap());
        let read = Cursors::from([("c1".into(), vec!["m1".into()]), ("c2".into(), vec![])]);
        assert_eq!(receiving.cursors(), read);
    }

    #[test]
    fn status_lists_the_live_holders_only() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(holders(home.path()).unwrap(), Vec::<Value>::new());
        let live = Receiving::new(home.path());
        live.take(Path::new("/work/a"), BASE, "agt_1").unwrap();
        // A holder whose process ended, and one whose process runs but
        // holds no lock, as a status that tried the lock would never see.
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let ended_pid = ended.id();
        ended.wait().unwrap();
        let receive = home.path().join("claude/receive");
        let holder = |folder: &str, pid: u32| {
            json!({"folder": folder, "agent": {"uid": "agt_2"}, "api_base": BASE, "pid": pid})
                .to_string()
        };
        std::fs::write(receive.join("dead.lock"), holder("/work/b", ended_pid)).unwrap();
        std::fs::write(
            receive.join("unlocked.lock"),
            holder("/work/c", std::process::id()),
        )
        .unwrap();

        let listed = holders(home.path()).unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        let folders: Vec<&Value> = listed.iter().map(|holder| &holder["folder"]).collect();
        assert!(!folders.contains(&&json!("/work/b")), "{listed:?}");
        let listed: Vec<Value> = listed
            .into_iter()
            .filter(|holder| holder["folder"] == "/work/a")
            .collect();
        assert_eq!(listed[0]["folder"], "/work/a");
        assert_eq!(listed[0]["agent"]["uid"], "agt_1");
        assert_eq!(listed[0]["api_base"], BASE);
        assert_eq!(listed[0]["pid"], std::process::id());
        // Looking didn't take the live holder's lock.
        let refused = Receiving::new(home.path()).take(Path::new("/work/a"), BASE, "agt_1");
        assert_eq!(refused.unwrap_err().code.name, "folder_in_use");
    }
}
