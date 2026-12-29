//! `latch browser setup`: the owner installs a browser engine on the host
//! after the fact (`install.sh --no-browser`, say). It runs the same
//! `browser-engines.sh` install.sh runs, from a copy carried in latch with
//! the pins it reads, so both download and check alike; then latch checks
//! the installed build as it does before every launch.
//!
//! It runs on this machine's own state directory, never over a connection,
//! and refuses a state directory logged in as an agent: an agent's browser
//! call never downloads an engine.

use std::process::Command;

use serde_json::{Value, json};

use super::engine::{CAMOUFOX, CFT};
use super::terminal_browser;
use crate::audit::{self, AuditLog};
use crate::cli::{EngineArg, OnOff};
use crate::failure::{Failure, code};
use crate::state::StateDir;

pub(super) const SAFARI_PAUSED: bool = true;
const PAUSE: &str = "Safari is paused in this release while we fix how latch stays in its own tab.";

pub(super) fn paused() -> Failure {
    Failure::new(
        code::not_enabled,
        format!(
            "{PAUSE} Your settings are saved. Use latch’s own browser with --engine chrome. Don’t ask the owner to turn Safari on."
        ),
    )
}

const SAFARI_ACCESS: &str = "All trusted agents can use your Safari sign-ins. They won’t ask each time. They can use every site you’re signed in to in Safari, including services you use to sign in or pay on other sites. Latch checks each new site against your request. Turning this on also allows Safari to browse your local network. To stop new agent Safari sessions, run `latch browser setup --engine safari --agent-sign-ins off`. Open sessions continue until closed. Local network settings are unchanged when you turn it off.";

/// What `browser-engines.sh` reads, at the paths it reads them from.
const FILES: [(&str, &[u8]); 8] = [
    (
        "browser-engines.sh",
        include_bytes!("../../browser-engines.sh"),
    ),
    (
        "install-packages.sh",
        include_bytes!("../../install-packages.sh"),
    ),
    ("src/browser/cft.json", include_bytes!("cft.json")),
    ("src/browser/camoufox.json", include_bytes!("camoufox.json")),
    (
        "camoufox/package.json",
        include_bytes!("../../camoufox/package.json"),
    ),
    (
        "camoufox/package-lock.json",
        include_bytes!("../../camoufox/package-lock.json"),
    ),
    (
        "camoufox/sqlite/package.json",
        include_bytes!("../../camoufox/sqlite/package.json"),
    ),
    (
        "camoufox/sqlite/index.js",
        include_bytes!("../../camoufox/sqlite/index.js"),
    ),
];

pub fn run(state: &StateDir, engine: EngineArg, choice: Option<OnOff>) -> Result<Value, Failure> {
    if state.load_config()?.is_some_and(|c| c.peer.kind == "agent") {
        return Err(Failure::new(
            code::owner_only,
            "only the host's owner can set up browsers".into(),
        ));
    }
    if let Some(choice) = choice {
        if !matches!(engine, EngineArg::Safari) {
            return Err(Failure::new(
                code::bad_arguments,
                "--agent-sign-ins requires --engine safari".into(),
            ));
        }
        let owner = state.require_login()?.peer;
        if owner.kind != "device" || !cfg!(target_os = "macos") {
            return Err(Failure::new(
                code::owner_only,
                "only a logged-in Mac owner can configure Safari".into(),
            ));
        }
        return safari(state, choice == OnOff::On, &owner.key, &owner.name);
    }
    if matches!(engine, EngineArg::Safari) {
        let setup = if SAFARI_PAUSED {
            format!("{PAUSE} Your settings are unchanged. Use --engine chrome.")
        } else {
            format!(
                "To opt in, run `latch browser setup --engine safari --agent-sign-ins on`. {SAFARI_ACCESS} Safari’s visible window can keep the display awake. Requires Accessibility, Automation and Develop > Allow JavaScript from Apple Events."
            )
        };
        return Ok(json!({"engine": "safari", "setup": setup}));
    }
    if matches!(engine, EngineArg::TerminalBrowser) {
        return Ok(json!({
            "engine": terminal_browser::ENGINE,
            "optional": true,
            "setup": terminal_browser::INSTALL,
            "start": "terminal-browser open",
            "profile": "Uses the owner's own browser profile and logins."
        }));
    }
    let name = engine.name();
    install(state, name)?;
    let (version, folder) = match engine {
        EngineArg::Cft => {
            CFT.verified(&state.path)?;
            (&CFT.version, CFT.folder(&state.path))
        }
        EngineArg::Camoufox => {
            CAMOUFOX.verified(&state.path)?;
            (&CAMOUFOX.version, CAMOUFOX.folder(&state.path))
        }
        EngineArg::TerminalBrowser | EngineArg::Safari => unreachable!("external engine"),
    };
    Ok(json!({"engine": name, "version": version, "folder": folder}))
}

/// Runs the carried `browser-engines.sh` for `engine` into `state`. Its
/// messages go to trace.log, so stdout keeps only latch's JSON and stderr
/// only its error line.
fn install(state: &StateDir, engine: &str) -> Result<(), Failure> {
    let local = |err: std::io::Error| Failure::new(code::setup_failed, err.to_string());
    let files = tempfile::tempdir().map_err(local)?;
    for (path, bytes) in FILES {
        let path = files.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a carried file is in a folder"))
            .map_err(local)?;
        std::fs::write(&path, bytes).map_err(local)?;
    }
    let (out, err) = crate::trace::output(&crate::trace::file(state)?)?;
    let status = Command::new("/bin/sh")
        .arg(files.path().join("browser-engines.sh"))
        .arg("--state-dir")
        .arg(&state.path)
        .arg(engine)
        .stdout(out)
        .stderr(err)
        .status()
        .map_err(local)?;
    if !status.success() {
        return Err(Failure::new(
            code::setup_failed,
            format!(
                "installing {engine} failed ({status}); its messages are in {}",
                state.path.join(crate::trace::FILE).display()
            ),
        ));
    }
    Ok(())
}

pub(super) fn safari(state: &StateDir, on: bool, key: &str, name: &str) -> Result<Value, Failure> {
    let io = |err: std::io::Error| Failure::new(code::state_io, err.to_string());
    let (_lock, mut settings) = super::egress::locked_host_settings(&state.path)?;
    let before = settings.clone();
    if on && !super::egress::local(&settings, Some("safari"))? {
        match &mut settings["allow_local_browsing"] {
            Value::Array(list) => list.push(json!("safari")),
            other => *other = json!(["safari"]),
        }
    }
    let fields = settings.as_object_mut().unwrap();
    fields.remove("prior_safari_agents");
    settings["agent_safari"] = json!(on);
    let path = state.path.join("host.json");
    if settings != before {
        let mut log = AuditLog::open(state.path.join(audit::FILE))?;
        crate::state::write_private(&path, settings.to_string().as_bytes()).map_err(io)?;
        let mut record = audit::record(key, None, "browser", "allow", "ok");
        record.caller_name = Some(name.into());
        record.args = json!({"command":"setup","engine":"safari","agent_sign_ins":on});
        if let Err(error) = log.append(record) {
            crate::state::write_private(&path, before.to_string().as_bytes()).map_err(io)?;
            return Err(error);
        }
    }
    let setup = if SAFARI_PAUSED {
        let choice = if on {
            "Saved “on” for all trusted agents when the pause ends. This replaces individual access and allows Safari to browse your local network now."
        } else {
            "Saved “off” for all agents, including those with individual access. Your local network settings are unchanged."
        };
        format!("{PAUSE} {choice}")
    } else if on {
        SAFARI_ACCESS.into()
    } else {
        "New agent Safari sessions are off. Open sessions continue until closed. Local network settings are unchanged.".into()
    };
    Ok(json!({"engine":"safari","setup":setup}))
}

/// Only the installer replacing a pre-switch app imports prior use.
pub(crate) fn migrate_safari(state: &std::path::Path, switch: i64) -> Result<(), Failure> {
    use std::os::unix::fs::MetadataExt;
    let (_lock, mut settings) = super::egress::locked_host_settings(state)?;
    // Restoring a backup can preserve mtime but changes inode status time.
    let path = state.join("host.json");
    let io = |err: std::io::Error| Failure::new(code::state_io, err.to_string());
    if settings.get("agent_safari").is_some()
        || !super::egress::local(&settings, Some("safari"))?
        || path.metadata().map_err(io)?.ctime() >= switch
    {
        return Ok(());
    }
    let mut agents = std::collections::BTreeSet::new();
    for record in audit::read_all(&state.join(audit::FILE))? {
        if record.op != "browser" || record.args["engine"] != "safari" {
            continue;
        }
        if record.args["command"] == "setup" && record.args["agent_sign_ins"].is_boolean() {
            return Ok(());
        }
        if record.args["command"] == "open"
            && record.decision == "allow"
            && record.outcome == "ok"
            && let Some(uid) = record.agent
            && let Ok(time) = record.time.parse::<jiff::Timestamp>()
            && time.as_second() < switch
        {
            agents.insert(uid);
        }
    }
    if !agents.is_empty() {
        settings["prior_safari_agents"] = json!(agents);
        crate::state::write_private(&path, settings.to_string().as_bytes()).map_err(io)?;
    }
    Ok(())
}

#[test]
fn safari_changes_appear_in_activity() {
    let dir = tempfile::tempdir().unwrap();
    let state = StateDir {
        path: dir.path().into(),
    };
    for on in [true, true, false] {
        let result = safari(&state, on, "device-key", "studio").unwrap();
        let setup = result["setup"].as_str().unwrap();
        if SAFARI_PAUSED {
            assert!(setup.contains(if on { "all trusted agents" } else { "off" }));
            assert!(setup.contains("local network"));
        }
        assert_eq!(setup.starts_with(PAUSE), SAFARI_PAUSED);
    }
    let path = state.path.join(audit::FILE);
    let records = audit::read_all(&path).unwrap();
    assert_eq!(records.len(), 2);
    for (record, choice) in records.iter().zip(["on", "off"]) {
        assert_eq!(record.caller, "device-key");
        assert_eq!(record.caller_name.as_deref(), Some("studio"));
        assert_eq!(
            crate::dashboard::recorded_command(record).unwrap(),
            format!("latch browser setup --engine safari --agent-sign-ins {choice}")
        );
    }
    std::fs::write(path, "invalid").unwrap();
    assert!(safari(&state, true, "device-key", "studio").is_err());
    assert_eq!(
        super::egress::host_settings(&state.path).unwrap()["agent_safari"],
        false
    );
}
