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
//! `<key>.json` keeps each chat's cursor (the last message handed over,
//! acknowledged), written only by the lock's holder: the next session to
//! take the lock carries on where the last one stopped.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::failure::{FAILED, FOLDER_IN_USE, Failure};

/// How often a server tries a taken lock before it is refused: `plow
/// status` holds it for an instant while it looks.
const TRIES: u32 = 5;
const BETWEEN_TRIES: Duration = Duration::from_millis(50);

type Cursors = BTreeMap<String, Option<String>>;

#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// Each chat's cursor; none for a chat to deliver from its first message.
    cursors: Cursors,
}

/// The lock this server holds, and the agent's cursors.
struct Held {
    _lock: File,
    file: PathBuf,
    cursors: Cursors,
}

pub struct Receiving {
    home: PathBuf,
    held: Mutex<Option<Held>>,
    /// Why this server doesn't receive, once it knows it won't.
    refused: Mutex<Option<Failure>>,
}

impl Receiving {
    pub fn new(home: &Path) -> Receiving {
        Receiving {
            home: home.join("claude").join("receive"),
            held: Mutex::new(None),
            refused: Mutex::new(None),
        }
    }

    /// Take the lock on the agent `agent`, reached at `base`, in `folder`.
    /// Refused, for good, while another live server holds it.
    pub async fn take(&self, folder: &Path, base: &str, agent: &str) -> Result<(), Failure> {
        let mut tries = 0;
        let taken = loop {
            tries += 1;
            match self.try_take(folder, base, agent) {
                Ok(false) if tries < TRIES => tokio::time::sleep(BETWEEN_TRIES).await,
                Ok(false) => break Err(in_use()),
                Ok(true) => break Ok(()),
                Err(failure) => break Err(failure),
            }
        };
        if let Err(failure) = &taken {
            *self.refused.lock().unwrap() = Some(failure.clone());
        }
        taken
    }

    /// Whether it took the lock; false when another server holds it.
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
            Err(TryLockError::WouldBlock) => return Ok(false),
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
        let cursors = read(&file)?.cursors;
        *self.held.lock().unwrap() = Some(Held {
            _lock: lock,
            file,
            cursors,
        });
        Ok(true)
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

    /// Move `chat`'s cursor to `id`. A cursor that can't be written stays
    /// where it was.
    pub fn advance(&self, chat: &str, id: Option<&str>) -> Result<(), Failure> {
        let mut held = self.held.lock().unwrap();
        let held = held.as_mut().expect("the lock taken");
        let mut cursors = held.cursors.clone();
        cursors.insert(chat.into(), id.map(str::to_owned));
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
    for path in paths {
        let Ok(lock) = File::open(&path) else {
            continue;
        };
        // A lock this process can take has no live holder; it goes again at
        // once, when `lock` closes.
        if !matches!(lock.try_lock(), Err(TryLockError::WouldBlock)) {
            continue;
        }
        let holder = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        holders.extend(holder);
    }
    Ok(holders)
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

fn read(file: &Path) -> Result<Record, Failure> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| broken(file, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Record::default()),
        Err(e) => Err(broken(file, e)),
    }
}

/// Written whole, then renamed over the old record.
fn write(file: &Path, record: &Record) -> Result<(), Failure> {
    let part = file.with_extension("json.part");
    let bytes = serde_json::to_vec(record).expect("a record is JSON");
    (std::fs::write(&part, bytes))
        .and_then(|()| std::fs::rename(&part, file))
        .map_err(|e| broken(file, e))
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
    use std::fs;

    use super::*;

    const BASE: &str = "https://api.plow.example/v1";

    #[tokio::test(start_paused = true)]
    async fn one_live_server_a_folder_receives_and_the_next_keeps_its_cursors() {
        let home = tempfile::tempdir().unwrap();
        let folder = Path::new("/work/agent");
        let first = Receiving::new(home.path());
        first.take(folder, BASE, "agt_1").await.unwrap();
        first.advance("c1", Some("m3")).unwrap();

        let second = Receiving::new(home.path());
        let refused = second.take(folder, BASE, "agt_1").await.unwrap_err();
        assert_eq!(refused.code.name, "folder_in_use");
        assert_eq!(second.refused().unwrap().code.name, "folder_in_use");
        // Another folder, or another agent, is apart.
        let elsewhere = Receiving::new(home.path());
        elsewhere
            .take(Path::new("/work/other"), BASE, "agt_9")
            .await
            .unwrap();
        Receiving::new(home.path())
            .take(folder, BASE, "agt_2")
            .await
            .unwrap();

        // Its process ends, and the OS lets the lock go.
        drop(first);
        let next = Receiving::new(home.path());
        next.take(folder, BASE, "agt_1").await.unwrap();
        assert_eq!(next.cursors()["c1"], Some("m3".to_owned()));

        // Folders whose names only differ where a file name can't are apart.
        let dotted = Receiving::new(home.path());
        dotted
            .take(Path::new("/work/a.b"), BASE, "agt_1")
            .await
            .unwrap();
        let underscored = Receiving::new(home.path());
        underscored
            .take(Path::new("/work/a_b"), BASE, "agt_1")
            .await
            .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn each_folder_keeps_its_own_cursors() {
        let home = tempfile::tempdir().unwrap();
        let here = Receiving::new(home.path());
        here.take(Path::new("/work/a"), BASE, "agt_1")
            .await
            .unwrap();
        here.advance("c1", Some("m1")).unwrap();
        let there = Receiving::new(home.path());
        there
            .take(Path::new("/work/b"), BASE, "agt_1")
            .await
            .unwrap();
        assert_eq!(there.cursors(), Cursors::new());
    }

    #[tokio::test(start_paused = true)]
    async fn status_lists_the_live_holders_only() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(holders(home.path()).unwrap(), Vec::<Value>::new());
        let live = Receiving::new(home.path());
        live.take(Path::new("/work/a"), BASE, "agt_1")
            .await
            .unwrap();
        let dead = Receiving::new(home.path());
        dead.take(Path::new("/work/b"), BASE, "agt_2")
            .await
            .unwrap();
        drop(dead);

        let listed = holders(home.path()).unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0]["folder"], "/work/a");
        assert_eq!(listed[0]["agent"]["uid"], "agt_1");
        assert_eq!(listed[0]["api_base"], BASE);
        assert_eq!(listed[0]["pid"], std::process::id());
        // Looking didn't take the live holder's lock.
        let refused = Receiving::new(home.path())
            .take(Path::new("/work/a"), BASE, "agt_1")
            .await;
        assert_eq!(refused.unwrap_err().code.name, "folder_in_use");
    }

    #[tokio::test(start_paused = true)]
    async fn a_cursor_that_cant_be_kept_is_not_moved() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let receiving = Receiving::new(home.path());
        receiving
            .take(Path::new("/work/a"), BASE, "agt_1")
            .await
            .unwrap();
        let agents = home.path().join("claude/receive");
        let mode = |mode| fs::set_permissions(&agents, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o555);
        let failed = receiving.advance("c1", Some("m1"));
        mode(0o755);
        assert!(failed.is_err());
        assert_eq!(receiving.cursors().get("c1"), None);
    }
}
