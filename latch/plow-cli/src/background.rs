//! `plow setup`'s last steps: the agent's folder runs as kitchen's sous in
//! the background, again at every login, and latch's host keeps running.
//!
//! The sous gets plow's plugin and MCP server through the folder's
//! `.kitchen.json`, with `PLOW_HOME` the folder's own `.plow`; cooks never get
//! plow. Nothing is registered with Claude Code.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::failure::{FAILED, Failure};

/// The programs and the launch agents folder setup works with.
pub struct Tools {
    pub plow: PathBuf,
    pub kitchen: PathBuf,
    pub latch: PathBuf,
    pub launch_agents: PathBuf,
}

/// Starts the agent in `folder` and latch's host; returns what to tell the
/// person, a line each.
pub fn run(folder: &Path, tools: &Tools) -> Result<Vec<String>, Failure> {
    write_kitchen_json(folder, &folder.join(".plow"), &tools.plow)?;
    write_login_agent(folder, tools)?;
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

/// A launch agent that opens the folder's kitchen at login, with this PATH,
/// since kitchen needs tmux and claude.
fn write_login_agent(folder: &Path, tools: &Tools) -> Result<(), Failure> {
    let slug = folder.file_name().unwrap_or_default().to_string_lossy();
    let label = format!("co.plow.agent.{slug}");
    let path = tools.launch_agents.join(format!("{label}.plist"));
    let string = |text: &str| {
        let text = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!("<string>{text}</string>")
    };
    let program = [
        tools.kitchen.to_string_lossy().as_ref(),
        "open",
        "--detach",
        "--resume",
    ]
    .map(string)
    .join("");
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\
         <key>Label</key>{}<key>ProgramArguments</key><array>{program}</array>\
         <key>WorkingDirectory</key>{}<key>EnvironmentVariables</key><dict><key>PATH</key>{}</dict>\
         <key>RunAtLoad</key><true/></dict></plist>\n",
        string(&label),
        string(&folder.to_string_lossy()),
        string(&std::env::var("PATH").unwrap_or_default()),
    );
    fs::create_dir_all(&tools.launch_agents)
        .and_then(|()| fs::write(&path, plist))
        .map_err(|e| cant(&path, e))
}

/// latch's host, started if it isn't running, and its login item on.
fn latch_host(latch: &Path) -> Result<String, Failure> {
    let here = Path::new(".");
    let status = run_json(latch, &["status", "--local"], here)?;
    if status["this_machine"]["hosting"]["ready"] != true {
        let again = run_json(latch, &["serve", "-d", "--again"], here);
        match again {
            Err(f) if f.details["error"]["code"] == "nothing_to_start_again" => {
                run_json(latch, &["serve", "-d"], here)?
            }
            again => again?,
        };
    }
    let mut item = run_json(latch, &["login-item"], here);
    if !matches!(&item, Ok(item) if item["login_item"] == "enabled") {
        item = run_json(latch, &["login-item", "--again"], here);
    }
    Ok(match item {
        Ok(item) if item["login_item"] == "enabled" => {
            "latch is running, and starts again when you log in.".into()
        }
        Ok(_) => "latch is running. To start it when you log in, allow Plow Latch in \
                  System Settings > General > Login Items & Extensions."
            .into(),
        Err(_) => "latch is running, but won't start again when you log in.".into(),
    })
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

    fn calls(dir: &Path) -> Vec<String> {
        let calls = fs::read_to_string(dir.join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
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
            launch_agents: dir.path().join("LaunchAgents"),
        };
        (dir, folder, tools)
    }

    const NEW_KITCHEN: &str = r#"*) echo '{"agent":"sous"}';;"#;
    const LATCH_RUNNING: &str = r#""status --local") echo '{"this_machine":{"hosting":{"ready":true}}}';;
"login-item") echo '{"login_item":"enabled"}';;"#;

    #[test]
    fn the_sous_gets_plow_from_the_folder_and_cooks_never_do() {
        let (_dir, folder, tools) = setup(NEW_KITCHEN, LATCH_RUNNING);
        run(&folder, &tools).unwrap();

        let home = folder.join(".plow");
        let plugin = home.join("claude/plugin/plow");
        assert!(plugin.join(".claude-plugin/plugin.json").is_file());
        let file: Value =
            serde_json::from_str(&fs::read_to_string(folder.join(".kitchen.json")).unwrap())
                .unwrap();
        let env = json!({"PLOW_HOME": home});
        assert_eq!(
            file["sous"]["claude"],
            json!({
                "pluginDirs": [plugin],
                "mcpServers": {"plow": {"command": "/opt/bin/plow", "args": ["mcp", "claude"], "env": env}},
                "settings": {"env": env},
            })
        );
        assert_eq!(
            file["cooks"]["claude"]["settings"],
            json!({
                "deniedMcpServers": [{"serverName": "plow"}],
                "enabledPlugins": {"plow@plow": false},
            })
        );
    }

    #[test]
    fn kitchen_opens_in_the_folder_now_and_at_every_login() {
        let (dir, folder, tools) = setup(NEW_KITCHEN, LATCH_RUNNING);
        let said = run(&folder, &tools).unwrap();

        assert_eq!(said[0], "Your agent is running in the background.");
        let opened = format!("{} kitchen open --detach --resume", folder.display());
        assert!(
            calls(dir.path()).contains(&opened),
            "{:?}",
            calls(dir.path())
        );
        let plist =
            fs::read_to_string(tools.launch_agents.join("co.plow.agent.robin.plist")).unwrap();
        let program = format!(
            "<array><string>{}</string><string>open</string><string>--detach</string><string>--resume</string></array>",
            tools.kitchen.display()
        );
        assert!(plist.contains(&program), "{plist}");
        let cwd = format!(
            "<key>WorkingDirectory</key><string>{}</string>",
            folder.display()
        );
        assert!(
            plist.contains(&cwd) && plist.contains("<key>RunAtLoad</key><true/>"),
            "{plist}"
        );
        if cfg!(target_os = "macos") {
            let path = tools.launch_agents.join("co.plow.agent.robin.plist");
            let lint = Command::new("plutil")
                .arg("-lint")
                .arg(&path)
                .output()
                .unwrap();
            assert!(lint.status.success(), "{lint:?}");
        }
    }

    #[test]
    fn a_running_agent_is_said_to_be_running_and_latch_is_left_alone() {
        let running = r#"*) echo '{"agent":"sous","already_running":true}';;"#;
        let (dir, folder, tools) = setup(running, LATCH_RUNNING);
        let said = run(&folder, &tools).unwrap();

        assert_eq!(
            said,
            [
                "Your agent is already running.",
                "latch is running, and starts again when you log in."
            ]
        );
        let latch: Vec<_> = calls(dir.path())
            .into_iter()
            .filter(|c| c.contains(" latch "))
            .collect();
        assert!(
            latch
                .iter()
                .all(|c| c.ends_with("latch status --local") || c.ends_with("latch login-item")),
            "{latch:?}"
        );
    }

    #[test]
    fn latch_starts_with_its_last_flags_or_plainly_and_its_login_item_goes_on() {
        let stopped = r#""status --local") echo '{"this_machine":{"hosting":{"ready":false}}}';;
"serve -d --again") echo '{"error":{"code":"nothing_to_start_again"}}' >&2; exit 2;;
"serve -d") echo '{}';;
"login-item") echo '{"login_item":"not_registered"}';;
"login-item --again") echo '{"login_item":"requires_approval"}';;"#;
        let (dir, folder, tools) = setup(NEW_KITCHEN, stopped);
        let said = run(&folder, &tools).unwrap();

        let latch: Vec<_> = calls(dir.path())
            .into_iter()
            .filter_map(|c| c.split_once(" latch ").map(|(_, args)| args.to_string()))
            .collect();
        assert_eq!(
            latch,
            [
                "status --local",
                "serve -d --again",
                "serve -d",
                "login-item",
                "login-item --again"
            ]
        );
        assert!(
            said[1].contains("allow Plow Latch in System Settings"),
            "{said:?}"
        );
    }

    #[test]
    fn a_latch_outside_the_app_still_runs_but_is_said_not_to_restart() {
        let bare = r#""status --local") echo '{"this_machine":{"hosting":{"ready":true}}}';;
login-item*) echo '{"error":{"code":"app_broken"}}' >&2; exit 1;;"#;
        let (_dir, folder, tools) = setup(NEW_KITCHEN, bare);
        let said = run(&folder, &tools).unwrap();
        assert_eq!(
            said[1],
            "latch is running, but won't start again when you log in."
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
