//! `plow setup`'s last steps: the agent's folder runs as kitchen's sous in
//! the background, and latch's host runs. Neither starts at login: after a
//! restart, setup run again starts whichever stopped.
//!
//! The sous gets plow's plugin and MCP server through the folder's
//! `.kitchen.json`, with `PLOW_HOME` the folder's own `.plow`; cooks never get
//! plow. Nothing is registered with Claude Code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::failure::{FAILED, Failure};

/// The programs setup works with.
pub struct Tools {
    pub plow: PathBuf,
    pub kitchen: PathBuf,
    pub latch: PathBuf,
}

/// Starts the agent in `folder` and latch's host; returns what to tell the
/// person, a line each.
pub fn run(folder: &Path, tools: &Tools) -> Result<Vec<String>, Failure> {
    write_kitchen_json(folder, &folder.join(".plow"), &tools.plow)?;
    // A kitchen whose sous runs answers `already_running`, or fails saying
    // it is already open.
    let running = match run_json(&tools.kitchen, &["open", "--detach", "--resume"], folder) {
        Ok(opened) => opened["already_running"] == true,
        Err(f) => f.details["said"]
            .as_str()
            .is_some_and(|s| s.contains("kitchen already open"))
            .then_some(true)
            .ok_or(f)?,
    };
    let mut said = vec![match running {
        true => "Your agent is already running.".to_string(),
        false => "Your agent is running in the background.".to_string(),
    }];
    said.push(latch_host(&tools.latch)?);
    Ok(said)
}

/// The folder's `.kitchen.json`, setup's own: the sous's plow, and the
/// cooks' lack of it in case plow is installed for every folder.
///
/// Each role's plow and latch are pinned to a folder here, over whatever
/// credential the person's shell or tmux carries: the sous's to the agent's
/// `.plow`, whose plugin also gives its latch the agent's own state folder;
/// the cooks' to `.plow/cooks`, which holds no credential, so a cook's
/// `latch` never acts as the owner.
fn write_kitchen_json(folder: &Path, home: &Path, plow: &Path) -> Result<(), Failure> {
    let pinned = |home: &Path| {
        json!({"PLOW_HOME": home, "PLOW_AGENT_TOKEN": "", "PLOW_TOKEN_FILE": "",
               "PLOW_API_BASE": "", "PLOW_API_URL": ""})
    };
    let env = pinned(home);
    let cooks = home.join("cooks");
    let mut cooks_env = pinned(&cooks);
    cooks_env["LATCH_STATE_DIR"] = json!(cooks.join("latch"));
    let file = json!({
        "sous": {"claude": {
            "pluginDirs": [crate::claude::write_plugin(home)?.join("plow")],
            "mcpServers": {"plow": {"command": plow, "args": ["mcp", "claude"], "env": env}},
            "settings": {"env": env},
        }},
        "cooks": {"claude": {"settings": {
            "enabledPlugins": {"plow@plow": false},
            "deniedMcpServers": [{"serverName": "plow"}],
            "env": cooks_env,
        }}},
    });
    let path = folder.join(".kitchen.json");
    let text = serde_json::to_string_pretty(&file).expect("JSON") + "\n";
    fs::write(&path, text).map_err(|e| cant(&path, e))
}

/// latch's host, started with its last flags (plainly when it has none)
/// unless it is running.
fn latch_host(latch: &Path) -> Result<String, Failure> {
    let here = Path::new(".");
    let status = run_json(latch, &["status", "--local"], here)?;
    // Running but not yet ready, it is waiting for Plow, which a start would
    // refuse as `already_serving`.
    if status["this_machine"]["hosting"]["running"] == true {
        return Ok("latch is already running.".into());
    }
    match run_json(latch, &["serve", "-d", "--again"], here) {
        Err(f) if f.details["error"]["code"] == "nothing_to_start_again" => {
            run_json(latch, &["serve", "-d"], here)?
        }
        again => again?,
    };
    Ok("latch is running.".into())
}

/// This PATH with where installers put programs ahead of it (plow's own
/// installer gets tmux from pixi on some Macs): kitchen, and the sous it
/// starts with its own PATH, need tmux and claude, which a shell whose
/// profile was never edited may not find.
fn with_installed(path: &str) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    let [local, pixi] = [".local/bin", ".pixi/bin"].map(|dir| home.join(dir).display().to_string());
    let first = [&local, &pixi, "/opt/homebrew/bin", "/usr/local/bin"];
    let rest = path
        .split(':')
        .filter(|dir| !dir.is_empty() && !first.contains(dir));
    let dirs: Vec<_> = first.into_iter().chain(rest).collect();
    dirs.join(":")
}

/// Runs `program args` in `dir` and reads the JSON it prints. A failure
/// carries the program's `error` and what it said.
fn run_json(program: &Path, args: &[&str], dir: &Path) -> Result<Value, Failure> {
    let command = format!("{} {}", program.display(), args.join(" "));
    let ran = Command::new(program)
        .args(args)
        .current_dir(dir)
        .env(
            "PATH",
            with_installed(&std::env::var("PATH").unwrap_or_default()),
        )
        // Run from inside a kitchen or an agent's session, kitchen would pick
        // that kitchen and latch that session's state folder, not the owner's.
        .env_remove("KITCHEN_INSTANCE")
        .env_remove("LATCH_STATE_DIR")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            Failure::new(FAILED, format!("Can't run `{command}`.")).detail("cause", e.to_string())
        })?;
    if ran.status.success() {
        let printed = serde_json::from_slice(&ran.stdout);
        return printed.map_err(|_| Failure::new(FAILED, format!("`{command}` printed no JSON.")));
    }
    let said = String::from_utf8_lossy(&ran.stderr).trim().to_string();
    let error: Value = serde_json::from_str(said.lines().last().unwrap_or("")).unwrap_or_default();
    Err(Failure::new(FAILED, format!("`{command}` failed."))
        .detail("error", error["error"].clone())
        .detail("said", said))
}

fn cant(path: &Path, e: impl ToString) -> Failure {
    Failure::new(FAILED, format!("Can't write {}.", path.display())).detail("cause", e.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in program that logs its folder and command line to `calls`,
    /// then runs the first of `cases` (shell `case` arms) its words match.
    fn fake(dir: &Path, name: &str, cases: &str) -> PathBuf {
        let path = dir.join(name);
        let log = dir.join("calls");
        let script = format!(
            "#!/bin/sh\necho \"$(pwd) {name} $*\" >> '{}'\ncase \"$*\" in\n{cases}\nesac\n",
            log.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Each call to `name`: its folder and arguments.
    fn calls(dir: &Path, name: &str) -> Vec<String> {
        let calls = fs::read_to_string(dir.join("calls")).unwrap_or_default();
        let name = format!(" {name} ");
        calls
            .lines()
            .filter_map(|c| {
                c.split_once(&name)
                    .map(|(cwd, args)| format!("{cwd}: {args}"))
            })
            .collect()
    }

    /// A fresh agent folder, a kitchen that answers `kitchen` and a latch
    /// that answers `latch`.
    fn setup(kitchen: &str, latch: &str) -> (tempfile::TempDir, PathBuf, Tools) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("agents/robin");
        fs::create_dir_all(&folder).unwrap();
        // As the programs see it from inside, /private/var for /var.
        let folder = folder.canonicalize().unwrap();
        let tools = Tools {
            plow: PathBuf::from("/opt/bin/plow"),
            kitchen: fake(dir.path(), "kitchen", kitchen),
            latch: fake(dir.path(), "latch", latch),
        };
        (dir, folder, tools)
    }

    const KITCHEN_STOPPED: &str = r#"*) echo '{"agent":"sous"}';;"#;
    const KITCHEN_RUNNING: &str = r#"*) echo '{"agent":"sous","already_running":true}';;"#;
    const KITCHEN_OPEN: &str =
        r#"*) echo 'ERR_KITCHEN kitchen already open; use kitchen attach sous' >&2; exit 1;;"#;
    const LATCH_RUNNING: &str =
        r#""status --local") echo '{"this_machine":{"hosting":{"running":true}}}';;"#;
    const LATCH_STOPPED: &str = r#""status --local") echo '{"this_machine":{"hosting":{"running":false}}}';;
"serve -d --again") echo '{}';;"#;

    #[test]
    fn the_sous_gets_plow_from_the_folder_and_cooks_never_do() {
        let (_dir, folder, tools) = setup(KITCHEN_STOPPED, LATCH_RUNNING);
        run(&folder, &tools).unwrap();

        let home = folder.join(".plow");
        let plugin = home.join("claude/plugin/plow");
        assert!(plugin.join(".claude-plugin/plugin.json").is_file());
        let file = fs::read_to_string(folder.join(".kitchen.json")).unwrap();
        let file: Value = serde_json::from_str(&file).unwrap();
        let unset = json!({"PLOW_AGENT_TOKEN": "", "PLOW_TOKEN_FILE": "", "PLOW_API_BASE": "", "PLOW_API_URL": ""});
        let mut env = unset.clone();
        env["PLOW_HOME"] = json!(home);
        let mut cooks = unset;
        cooks["PLOW_HOME"] = json!(home.join("cooks"));
        cooks["LATCH_STATE_DIR"] = json!(home.join("cooks/latch"));
        let plow = json!({"command": "/opt/bin/plow", "args": ["mcp", "claude"], "env": env});
        assert_eq!(
            file,
            json!({
                "sous": {"claude": {
                    "pluginDirs": [plugin],
                    "mcpServers": {"plow": plow},
                    "settings": {"env": env},
                }},
                "cooks": {"claude": {"settings": {
                    "enabledPlugins": {"plow@plow": false},
                    "deniedMcpServers": [{"serverName": "plow"}],
                    "env": cooks,
                }}},
            })
        );
    }

    /// After a restart either may have stopped: a rerun starts only that,
    /// the kitchen in the agent's folder. A sous already open is running
    /// however kitchen says so.
    #[test]
    fn a_rerun_starts_only_what_stopped() {
        let opening = "Your agent is running in the background.";
        let opened = "Your agent is already running.";
        let (starting, started) = ("latch is running.", "latch is already running.");
        let status = ["status --local"].as_slice();
        let restart = ["status --local", "serve -d --again"].as_slice();
        for (kitchen, latch, said, args) in [
            (KITCHEN_STOPPED, LATCH_STOPPED, [opening, starting], restart),
            (KITCHEN_RUNNING, LATCH_RUNNING, [opened, started], status),
            (KITCHEN_STOPPED, LATCH_RUNNING, [opening, started], status),
            (KITCHEN_RUNNING, LATCH_STOPPED, [opened, starting], restart),
            (KITCHEN_OPEN, LATCH_RUNNING, [opened, started], status),
        ] {
            let (dir, folder, tools) = setup(kitchen, latch);
            assert_eq!(run(&folder, &tools).unwrap(), said);
            let open = format!("{}: open --detach --resume", folder.display());
            assert_eq!(calls(dir.path(), "kitchen"), [open]);
            let latch = calls(dir.path(), "latch");
            let latch: Vec<_> = latch
                .iter()
                .map(|c| c.split_once(": ").unwrap().1)
                .collect();
            assert_eq!(latch, args);
        }
    }

    #[test]
    fn a_host_that_never_ran_starts_plainly_and_any_other_failure_is_reported() {
        let never = r#""status --local") echo '{"this_machine":{"hosting":{"running":false}}}';;
"serve -d --again") echo '{"error":{"code":"nothing_to_start_again"}}' >&2; exit 2;;
"serve -d") echo '{}';;"#;
        let (dir, folder, tools) = setup(KITCHEN_STOPPED, never);
        assert_eq!(run(&folder, &tools).unwrap()[1], "latch is running.");
        let last = calls(dir.path(), "latch").pop().unwrap();
        assert!(last.ends_with(": serve -d"), "{last}");

        let bad = r#""status --local") echo '{"this_machine":{"hosting":{"running":false}}}';;
"serve -d --again") echo '{"error":{"code":"bad_serve_args"}}' >&2; exit 2;;
"serve -d") echo '{}';;"#;
        let (dir, folder, tools) = setup(KITCHEN_STOPPED, bad);
        let failed = run(&folder, &tools).unwrap_err();
        assert_eq!(failed.details["error"]["code"], "bad_serve_args");
        assert!(
            !calls(dir.path(), "latch")
                .iter()
                .any(|c| c.ends_with(": serve -d"))
        );
    }

    #[test]
    fn a_kitchen_that_fails_is_one_error_with_what_it_said_and_had_installers_on_path() {
        let broken = r#"*) echo "$PATH" >&2; echo 'ERR_KITCHEN tmux not found' >&2; exit 1;;"#;
        let (_dir, folder, tools) = setup(broken, LATCH_RUNNING);
        let failed = run(&folder, &tools).unwrap_err();
        assert!(
            failed.message.contains("open --detach --resume"),
            "{}",
            failed.message
        );
        assert!(
            failed.details["said"]
                .as_str()
                .unwrap()
                .contains("tmux not found")
        );
        let home = std::env::home_dir().unwrap();
        let first = format!(
            "{}:{}:/opt/homebrew/bin:/usr/local/bin:",
            home.join(".local/bin").display(),
            home.join(".pixi/bin").display()
        );
        let said = failed.details["said"].as_str().unwrap();
        assert!(said.starts_with(&first), "{said}");
        let path = with_installed("/usr/bin:/opt/homebrew/bin:");
        assert_eq!(path, format!("{first}/usr/bin"));
    }
}
