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
    let opened = run_json(&tools.kitchen, &["open", "--detach", "--resume"], folder)?;
    let mut said = vec![match opened["already_running"] == true {
        true => "Your agent is already running.".to_string(),
        false => "Your agent is running in the background.".to_string(),
    }];
    said.push(latch_host(&tools.latch)?);
    Ok(said)
}

/// What setup says last, `name` the agent's.
pub fn ending(name: &str, folder: &Path) -> String {
    let home = std::env::home_dir().unwrap_or_default();
    let shown = match folder.strip_prefix(&home) {
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => folder.display().to_string(),
    };
    format!(
        "Done. {name} is running and just texted you. Check your phone.\n\
         {name} runs in the background. To watch it work:\n   cd {shown} && kitchen attach"
    )
}

/// The folder's `.kitchen.json`, setup's own: the sous's plow, and the
/// cooks' lack of it in case plow is installed for every folder.
fn write_kitchen_json(folder: &Path, home: &Path, plow: &Path) -> Result<(), Failure> {
    let env = json!({"PLOW_HOME": home});
    let file = json!({
        "sous": {"claude": {
            "pluginDirs": [crate::claude::write_plugin(home)?.join("plow")],
            "mcpServers": {"plow": {"command": plow, "args": ["mcp", "claude"], "env": env}},
            "settings": {"env": env},
        }},
        "cooks": {"claude": {"settings": {
            "enabledPlugins": {"plow@plow": false},
            "deniedMcpServers": [{"serverName": "plow"}],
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
    if status["this_machine"]["hosting"]["ready"] == true {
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

/// Runs `program args` in `dir` and reads the JSON it prints. A failure
/// carries the program's `error` and what it said.
fn run_json(program: &Path, args: &[&str], dir: &Path) -> Result<Value, Failure> {
    let command = format!("{} {}", program.display(), args.join(" "));
    let ran = Command::new(program)
        .args(args)
        .current_dir(dir)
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
    const LATCH_RUNNING: &str =
        r#""status --local") echo '{"this_machine":{"hosting":{"ready":true}}}';;"#;
    const LATCH_STOPPED: &str = r#""status --local") echo '{"this_machine":{"hosting":{"ready":false}}}';;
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
        let env = json!({"PLOW_HOME": home});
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
                }}},
            })
        );
    }

    /// After a restart both are stopped: setup starts each, the kitchen in
    /// the agent's folder.
    #[test]
    fn a_rerun_starts_a_stopped_agent_and_host() {
        let (dir, folder, tools) = setup(KITCHEN_STOPPED, LATCH_STOPPED);
        let said = run(&folder, &tools).unwrap();

        assert_eq!(
            said,
            [
                "Your agent is running in the background.",
                "latch is running."
            ]
        );
        let open = format!("{}: open --detach --resume", folder.display());
        assert_eq!(calls(dir.path(), "kitchen"), [open]);
        let latch: Vec<_> = calls(dir.path(), "latch")
            .into_iter()
            .map(|c| c.split_once(": ").unwrap().1.to_string())
            .collect();
        assert_eq!(latch, ["status --local", "serve -d --again"]);
    }

    #[test]
    fn a_rerun_with_both_running_starts_neither_again() {
        let (dir, folder, tools) = setup(KITCHEN_RUNNING, LATCH_RUNNING);
        let said = run(&folder, &tools).unwrap();

        assert_eq!(
            said,
            [
                "Your agent is already running.",
                "latch is already running."
            ]
        );
        let latch = calls(dir.path(), "latch");
        assert!(
            latch.len() == 1 && latch[0].ends_with(": status --local"),
            "{latch:?}"
        );
    }

    #[test]
    fn a_host_that_never_ran_starts_plainly_and_any_other_failure_is_reported() {
        let never = r#""status --local") echo '{"this_machine":{"hosting":{"ready":false}}}';;
"serve -d --again") echo '{"error":{"code":"nothing_to_start_again"}}' >&2; exit 2;;
"serve -d") echo '{}';;"#;
        let (dir, folder, tools) = setup(KITCHEN_STOPPED, never);
        assert_eq!(run(&folder, &tools).unwrap()[1], "latch is running.");
        let last = calls(dir.path(), "latch").pop().unwrap();
        assert!(last.ends_with(": serve -d"), "{last}");

        let bad = r#""status --local") echo '{"this_machine":{"hosting":{"ready":false}}}';;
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
    fn a_kitchen_that_fails_is_one_error_with_what_it_said() {
        let broken = r#"*) echo '{"error":{"code":"x","message":"tmux not found"}}' >&2; exit 1;;"#;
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
    }

    #[test]
    fn the_ending_says_how_to_watch_the_agent() {
        let folder = std::env::home_dir().unwrap().join("Plow/agents/robin");
        let ending = ending("Robin", &folder);
        assert!(
            ending.starts_with("Done. Robin is running and just texted you."),
            "{ending}"
        );
        assert!(
            ending.ends_with("\n   cd ~/Plow/agents/robin && kitchen attach"),
            "{ending}"
        );
    }
}
