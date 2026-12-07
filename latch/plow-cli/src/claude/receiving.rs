//! Which session receives an agent's chats, and how far each chat was
//! handed over. One record per (API base, agent):
//! `<home>/claude/agents/<key>.json`, with `<key>.lock` beside it.
//!
//! The session holding the claim holds the lock file's lock for as long as
//! its server runs, so a dead holder's claim can be taken, and only the
//! holder writes the record. Each chat's cursor (the last message handed
//! over, acknowledged) belongs to the agent, not the session, so a new
//! holder carries on where the last one stopped.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::failure::{FAILED, Failure, RECEIVING_ELSEWHERE};

#[derive(Clone, Default, Serialize, Deserialize)]
struct Record {
    /// The API base and the agent's uid the record is kept for.
    #[serde(default)]
    base: String,
    #[serde(default)]
    agent: String,
    /// Who receives: one claim, on every chat, for now.
    claims: Vec<Claim>,
    /// Each chat's cursor; none while the chat had no message.
    cursors: BTreeMap<String, Option<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub chats: String,
    pub holder: Holder,
    pub since: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    pub session: String,
}

/// This server's claim, while it holds one.
struct Held {
    file: PathBuf,
    _lock: File,
    record: Record,
}

pub struct Receiving {
    home: PathBuf,
    held: Mutex<Option<Held>>,
}

impl Receiving {
    pub fn new(home: &Path) -> Receiving {
        Receiving {
            home: home.join("claude").join("agents"),
            held: Mutex::new(None),
        }
    }

    /// Take the claim on the agent `agent` reached at `base` for the session
    /// `session`: refused while another live session holds it. Kept when
    /// this server already holds it for that session.
    pub fn take(&self, base: &str, agent: &str, session: &str) -> Result<Claim, Failure> {
        self.claim(base, agent, session, false)
            .map(|claim| claim.expect("a claim taken"))
    }

    /// Take the claim back for the session `session` when the record says
    /// that session held it last and no live session holds it now, as after
    /// `claude --resume`. None when it isn't that session's to take back.
    pub fn take_back(&self, base: &str, agent: &str, session: &str) -> Option<Claim> {
        self.claim(base, agent, session, true).ok().flatten()
    }

    fn claim(
        &self,
        base: &str,
        agent: &str,
        session: &str,
        back: bool,
    ) -> Result<Option<Claim>, Failure> {
        let mut held = self.held.lock().unwrap();
        if let Some(held) = held.as_ref() {
            let claim = held.record.claims.first();
            return Ok(claim
                .filter(|claim| claim.holder.session == session)
                .cloned());
        }
        let key = key(base, agent);
        let file = self.home.join(format!("{key}.json"));
        let lock = std::fs::create_dir_all(&self.home)
            .and_then(|()| {
                File::options()
                    .create(true)
                    .append(true)
                    .open(file.with_extension("lock"))
            })
            .map_err(|e| broken(&file, e))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let holder = read(&file)?
                    .claims
                    .into_iter()
                    .next()
                    .map(|claim| claim.holder);
                let failure = Failure::new(
                    RECEIVING_ELSEWHERE,
                    "Another Claude Code session receives this agent's chats.",
                )
                .next("Call stop_receiving in that session, or end it, then try again.");
                return Err(match holder {
                    Some(holder) => failure.detail("holder", serde_json::json!(holder)),
                    None => failure,
                });
            }
            Err(TryLockError::Error(e)) => return Err(broken(&file, e)),
        }
        let mut record = read(&file)?;
        let last = record
            .claims
            .first()
            .map(|claim| claim.holder.session.as_str());
        if back && last != Some(session) {
            return Ok(None);
        }
        let claim = Claim {
            chats: "*".into(),
            holder: Holder {
                session: session.into(),
            },
            since: jiff::Timestamp::now().to_string(),
        };
        record.base = base.into();
        record.agent = agent.into();
        record.claims = vec![claim.clone()];
        write(&file, &record)?;
        *held = Some(Held {
            file,
            _lock: lock,
            record,
        });
        Ok(Some(claim))
    }

    /// Give the claim up, if this server holds it.
    pub fn release(&self) -> Result<(), Failure> {
        let Some(mut held) = self.held.lock().unwrap().take() else {
            return Ok(());
        };
        held.record.claims.clear();
        write(&held.file, &held.record)
    }

    /// The chats' cursors, while this server holds the claim.
    pub fn cursors(&self) -> Option<BTreeMap<String, Option<String>>> {
        let held = self.held.lock().unwrap();
        held.as_ref().map(|held| held.record.cursors.clone())
    }

    pub fn holding(&self) -> bool {
        self.held.lock().unwrap().is_some()
    }

    /// Move `chat`'s cursor to `id`, while this server holds the claim. A
    /// cursor that can't be written stays where it was.
    pub fn advance(&self, chat: &str, id: Option<&str>) -> Result<(), Failure> {
        let mut held = self.held.lock().unwrap();
        let Some(held) = held.as_mut() else {
            return Ok(());
        };
        let mut record = held.record.clone();
        record.cursors.insert(chat.into(), id.map(str::to_owned));
        write(&held.file, &record)?;
        held.record = record;
        Ok(())
    }
}

/// Each claim kept under `home`, for `plow status`: the agent, the API base,
/// who holds it and whether that session's server still runs.
pub fn claims(home: &Path) -> Result<Vec<serde_json::Value>, Failure> {
    let folder = home.join("claude").join("agents");
    let listed = match std::fs::read_dir(&folder) {
        Ok(listed) => listed,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(broken(&folder, e)),
    };
    let mut files: Vec<PathBuf> = (listed.flatten())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    let mut claims = Vec::new();
    for file in files {
        let record = read(&file)?;
        // A lock this process can take has no live holder; it goes again
        // at once.
        let live = File::open(file.with_extension("lock"))
            .is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
        for claim in record.claims {
            claims.push(serde_json::json!({
                "agent": {"uid": record.agent},
                "api_base": record.base,
                "chats": claim.chats,
                "holder": claim.holder,
                "since": claim.since,
                "live": live,
            }));
        }
    }
    Ok(claims)
}

/// The record's name for an agent at a base: both, with anything but
/// letters, digits, `-` and `_` made `_`.
fn key(base: &str, agent: &str) -> String {
    let clean = |text: &str| -> String {
        (text.chars())
            .map(
                |c| match c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    true => c,
                    false => '_',
                },
            )
            .collect()
    };
    format!("{}--{}", clean(base), clean(agent))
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

    #[test]
    fn one_live_session_holds_the_claim_and_a_new_holder_keeps_the_cursors() {
        let home = tempfile::tempdir().unwrap();
        let first = Receiving::new(home.path());
        let second = Receiving::new(home.path());
        first.take(BASE, "agt_1", "s-a").unwrap();
        first.advance("c1", Some("m3")).unwrap();

        let refused = second.take(BASE, "agt_1", "s-b").unwrap_err();
        assert_eq!(refused.code.name, "receiving_elsewhere");
        assert_eq!(
            refused.details["holder"],
            serde_json::json!({"session": "s-a"})
        );
        // Another agent, or the same agent through another base, is apart.
        second.take(BASE, "agt_2", "s-b").unwrap();
        Receiving::new(home.path())
            .take("https://other.example", "agt_1", "s-c")
            .unwrap();

        first.release().unwrap();
        assert!(!first.holding());
        let taken = Receiving::new(home.path());
        taken.take(BASE, "agt_1", "s-b").unwrap();
        assert_eq!(taken.cursors().unwrap()["c1"], Some("m3".to_owned()));
    }

    #[test]
    fn status_lists_each_claim_and_whether_its_holder_lives() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(
            claims(home.path()).unwrap(),
            Vec::<serde_json::Value>::new()
        );
        let live = Receiving::new(home.path());
        live.take(BASE, "agt_1", "s-a").unwrap();
        let dead = Receiving::new(home.path());
        dead.take(BASE, "agt_2", "s-b").unwrap();
        drop(dead);

        let listed = claims(home.path()).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0]["agent"]["uid"], "agt_1");
        assert_eq!(listed[0]["api_base"], BASE);
        assert_eq!(listed[0]["holder"]["session"], "s-a");
        assert_eq!(listed[0]["live"], true);
        assert_eq!(listed[1]["agent"]["uid"], "agt_2");
        assert_eq!(listed[1]["live"], false);
        // Looking didn't take the live holder's lock.
        assert_eq!(
            Receiving::new(home.path())
                .take(BASE, "agt_1", "s-c")
                .unwrap_err()
                .code
                .name,
            "receiving_elsewhere"
        );
    }

    #[test]
    fn a_cursor_that_cant_be_kept_is_not_moved() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let receiving = Receiving::new(home.path());
        receiving.take(BASE, "agt_1", "s-a").unwrap();
        let agents = home.path().join("claude/agents");
        let mode = |mode| fs::set_permissions(&agents, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o555);
        let failed = receiving.advance("c1", Some("m1"));
        mode(0o755);
        assert!(failed.is_err());
        assert_eq!(receiving.cursors().unwrap().get("c1"), None);
    }

    #[test]
    fn a_dead_holders_claim_comes_back_only_to_its_own_session() {
        let home = tempfile::tempdir().unwrap();
        let first = Receiving::new(home.path());
        first.take(BASE, "agt_1", "s-a").unwrap();
        // The server ends without releasing: its lock goes with it.
        drop(first);

        let fork = Receiving::new(home.path());
        assert_eq!(fork.take_back(BASE, "agt_1", "s-fork"), None);
        assert!(!fork.holding());
        let resumed = Receiving::new(home.path());
        let claim = resumed.take_back(BASE, "agt_1", "s-a").unwrap();
        assert_eq!(claim.holder.session, "s-a");
    }
}
