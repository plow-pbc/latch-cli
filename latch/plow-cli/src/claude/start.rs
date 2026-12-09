//! `plow claude [DIR]`: start Claude Code as this machine's Plow agent, in
//! a folder it already trusts, with plow's plugin installed.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use super::install::{Scope, claude_not_found, install, list_plugins, write_plugin};
use crate::auth;
use crate::failure::{FAILED, Failure};

/// Becomes `claude` in `dir` (default `~/plow`, made if missing), passing
/// it `args`; returns only if that fails.
pub fn start(dir: Option<PathBuf>, args: Vec<OsString>) -> Failure {
    match prepare(dir) {
        Ok(dir) => {
            let mut claude = Command::new("claude");
            claude.args(args).current_dir(&dir);
            as_the_agent(&mut claude);
            claude_not_found(claude.exec())
        }
        Err(failure) => failure,
    }
}

fn prepare(dir: Option<PathBuf>) -> Result<PathBuf, Failure> {
    let home = std::env::home_dir().expect("a home folder");
    let dir = dir.unwrap_or_else(|| home.join("plow"));
    let dir = fs::create_dir_all(&dir)
        .and_then(|()| fs::canonicalize(&dir))
        .map_err(|e| cant("make", &dir, e))?;
    // An update replaces plow but not the plugin it wrote; the two must match.
    write_plugin(&super::home())?;
    if !plow_installed(Path::new("claude"))? {
        install(Scope::User)?;
    }
    // Claude Code keeps its user config in $CLAUDE_CONFIG_DIR, else in home.
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
    let config = config_dir.map_or(home, PathBuf::from).join(".claude.json");
    trust(&config, &dir)?;
    Ok(dir)
}

/// Sets what makes the `latch` Claude runs this machine's Plow agent: a
/// state folder of its own, `$PLOW_HOME/latch`, and plow's credential. On
/// a Mac that is the agent's token and its API base; behind an exe.dev
/// proxy only the base, which the proxy adds the token to. Without a
/// credential Claude still starts, and plow's tools say what is missing.
/// The folder latch installs to goes on `PATH` if it isn't there.
fn as_the_agent(claude: &mut Command) {
    claude.env("LATCH_STATE_DIR", super::home().join("latch"));
    if let Ok(credential) = auth::resolve(&auth::Sources::from_env()) {
        claude.env("PLOW_API_BASE", &credential.api_base);
        if let Some(token) = credential.token() {
            claude.env("PLOW_AGENT_TOKEN", token);
        }
    }
    let bin = std::env::home_dir()
        .expect("a home folder")
        .join(".local/bin");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if !dirs.contains(&bin) {
        dirs.push(bin);
        claude.env(
            "PATH",
            std::env::join_paths(dirs).expect("PATH holds no `:`"),
        );
    }
}

/// Whether plow's plugin is installed for every folder.
fn plow_installed(claude: &Path) -> Result<bool, Failure> {
    let plugins = list_plugins(claude)?;
    Ok(plugins
        .iter()
        .any(|plugin| plugin["id"] == "plow@plow" && plugin["scope"] == "user"))
}

/// Record in Claude Code's config that `dir`'s trust dialog was accepted,
/// as accepting it would. Claude Code matches the folder's real path.
fn trust(config: &Path, dir: &Path) -> Result<(), Failure> {
    let mut settings = match fs::read(config) {
        Ok(text) => serde_json::from_slice(&text).map_err(|e| {
            Failure::new(FAILED, format!("{} is not JSON.", config.display()))
                .detail("cause", e.to_string())
        })?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(cant("read", config, e)),
    };
    let project = &mut settings["projects"][dir.to_string_lossy().as_ref()];
    if project["hasTrustDialogAccepted"] == true {
        return Ok(());
    }
    project["hasTrustDialogAccepted"] = true.into();
    // A whole new file goes in its place, so Claude Code never reads half.
    // It is this process's own and private from the start: the config can
    // hold credentials.
    let staged = config.with_extension(format!("json.plow-{}", std::process::id()));
    let text = serde_json::to_string_pretty(&settings).expect("JSON");
    fs::create_dir_all(config.parent().expect("a file in a folder"))
        .and_then(|()| {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&staged)?;
            file.write_all(text.as_bytes())
        })
        .and_then(|()| fs::rename(&staged, config))
        .map_err(|e| cant("write", config, e))
}

fn cant(what: &str, path: &Path, e: io::Error) -> Failure {
    Failure::new(FAILED, format!("Can't {what} {}.", path.display())).detail("cause", e.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::Value;

    use super::*;

    #[test]
    fn trusting_a_folder_keeps_the_rest_of_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        let before = json!({
            "userID": "u",
            "projects": {"/a": {"hasTrustDialogAccepted": false, "allowedTools": ["x"]}},
        });
        fs::write(&config, before.to_string()).unwrap();

        trust(&config, Path::new("/a")).unwrap();
        trust(&config, Path::new("/b c")).unwrap();

        let after: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert_eq!(
            after,
            json!({
                "userID": "u",
                "projects": {
                    "/a": {"hasTrustDialogAccepted": true, "allowedTools": ["x"]},
                    "/b c": {"hasTrustDialogAccepted": true},
                },
            })
        );
        let mode = fs::metadata(&config).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_config_that_is_not_json_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        fs::write(&config, "{oops").unwrap();
        assert_eq!(
            trust(&config, Path::new("/a")).unwrap_err().code.name,
            "failed"
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), "{oops");
    }
}
