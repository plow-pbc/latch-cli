//! `plow setup`'s last steps: the agent's folder runs as kitchen's sous in
//! the background, and latch's host runs. Neither starts at login: after a
//! restart, setup run again starts whichever stopped.
//!
//! The sous gets plow's plugin, which brings its MCP server, through the
//! folder's `.kitchen.json`, with `PLOW_HOME` the folder's own `.plow`; cooks
//! never get plow. Nothing is registered with Claude Code.

use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::failure::{FAILED, Failure};

/// Where plow and latch take an agent's credential or a Plow from.
const PLOW_SESSION_ENV: [&str; 4] = [
    "PLOW_AGENT_TOKEN",
    "PLOW_TOKEN_FILE",
    "PLOW_API_BASE",
    "PLOW_API_URL",
];

/// The programs setup works with.
pub struct Tools {
    pub kitchen: PathBuf,
    pub latch: PathBuf,
}

/// Starts the agent in `folder`, or a team without one, and latch's host if
/// `host`; returns what to tell the person, a line each.
pub fn run(folder: &Path, tools: &Tools, agent: bool, host: bool) -> Result<Vec<String>, Failure> {
    write_kitchen_json(folder, agent)?;
    // A kitchen whose sous runs answers `already_running`, or fails saying
    // it is already open. One with no saved sous to resume starts afresh.
    let said = |f: &Failure, what: &str| {
        (f.details.get("said").and_then(Value::as_str)).is_some_and(|s| s.contains(what))
    };
    // Claude's first-run screens hold a new sous from taking tickets until
    // the person answers them in the attach that follows; a kitchen that can
    // return before then does, one that can't waits.
    let detach: &[&str] = match returns_early(&tools.kitchen, folder) {
        true => &["open", "--detach", "--no-wait"],
        false => &["open", "--detach"],
    };
    let open = |more: &[&str]| run_json(kitchen(&tools.kitchen), &[detach, more].concat(), folder);
    let opened = match open(&["--resume"]) {
        Err(f) if said(&f, "No saved kitchen in this folder") => open(&[]),
        opened => opened,
    };
    let running = match opened {
        Ok(opened) => opened["already_running"] == true,
        Err(f) if said(&f, "kitchen already open") => true,
        Err(f) => return Err(f),
    };
    let mut said = vec![match running {
        true => "Your agent is already running.".to_string(),
        false => "Your agent is running in the background.".to_string(),
    }];
    if host {
        said.push(latch_host(&tools.latch)?);
    }
    Ok(said)
}

/// kitchen acting for the owner, finding the programs it runs where
/// installers put them. Run from inside a kitchen, it would pick that one.
pub(crate) fn kitchen(kitchen: &Path) -> Command {
    let mut command = for_owner(kitchen);
    let path = with_installed(&std::env::var("PATH").unwrap_or_default());
    command.env_remove("KITCHEN_INSTANCE").env("PATH", path);
    command
}

/// Whether this kitchen's `open --detach` takes `--no-wait`.
fn returns_early(path: &Path, folder: &Path) -> bool {
    let help = kitchen(path)
        .args(["open", "--help"])
        .current_dir(folder)
        .stdin(Stdio::null())
        .output();
    help.is_ok_and(|help| String::from_utf8_lossy(&help.stdout).contains("--no-wait"))
}

/// A team `folder`'s `.plow`, refused if it, or a latch folder in it, isn't
/// plow's own, if a link stands where plow writes there (its plugin, its
/// records and the files chats send), or if it holds a credential other than
/// its agent's.
pub(crate) fn checked_team_home(folder: &Path) -> Result<PathBuf, Failure> {
    let home = folder.join(".plow");
    not_a_link(&home)?;
    check_latch(&home)?;
    for dir in ["claude/receive", "files"] {
        without_links(&home.join(dir))?;
    }
    // Plow and latch save none of these, and a session would sign in with
    // it: a cook's, a lead's without a line, or latch's ahead of the agent's.
    for held in [
        "cooks/agent.env",
        "latch/plow-token",
        "cooks/latch/plow-token",
    ] {
        let held = home.join(held);
        let gone = |e: std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        if !held.symlink_metadata().is_err_and(gone) {
            let message = format!(
                "{} is a Plow login that isn't this team's. Move it out of the folder, then try again.",
                held.display()
            );
            return Err(Failure::new(FAILED, message));
        }
    }
    for (file, _) in crate::claude::PLUGIN {
        let file = home.join("claude/plugin").join(file);
        for path in file.ancestors().take_while(|path| *path != home) {
            not_a_link(path)?;
        }
    }
    Ok(home)
}

/// Refuses `home`, a `PLOW_HOME`, if a latch folder a session of its uses is
/// a link, or holds one: plow and latch make neither.
pub(crate) fn check_latch(home: &Path) -> Result<(), Failure> {
    let cooks = home.join("cooks");
    not_a_link(&cooks)?;
    without_links(&home.join("latch"))?;
    without_links(&cooks.join("latch"))
}

/// Refuses `dir` if it's a link, or holds one.
fn without_links(dir: &Path) -> Result<(), Failure> {
    not_a_link(dir)?;
    let cant_read =
        |e: std::io::Error| Failure::new(FAILED, format!("Can't read {}: {e}", dir.display()));
    if dir.try_exists().map_err(cant_read)? {
        for entry in fs::read_dir(dir).map_err(cant_read)? {
            not_a_link(&entry.map_err(cant_read)?.path())?;
        }
    }
    Ok(())
}

fn not_a_link(path: &Path) -> Result<(), Failure> {
    if !path.is_symlink() {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(path).display();
    let message = format!(
        "{} is a link. Move the link out of {folder}, then try again.",
        path.display()
    );
    Err(Failure::new(FAILED, message))
}

/// The folder's `.kitchen.json`, setup's own: the sous's plow, and the
/// cooks' lack of it in case plow is installed for every folder.
///
/// Each role's plow and latch are pinned to a folder here, over whatever
/// credential the person's shell or tmux carries, latch to `latch` in each:
/// the sous's to the agent's `.plow`, whose plugin also gives latch its token;
/// the cooks' to `.plow/cooks`, which holds no credential, so a cook's
/// `latch` never acts as the owner. Codex cooks get the same variables as
/// Claude ones. Without an `agent`, the sous is set up as the Claude cooks are.
pub(crate) fn write_kitchen_json(folder: &Path, agent: bool) -> Result<(), Failure> {
    let home = checked_team_home(folder)?;
    // Whole, as the sous may start in another folder.
    let home = &std::path::absolute(home).map_err(|e| crate::cant_write(folder, e))?;
    let pinned = |home: &Path| {
        let mut env = json!({"PLOW_HOME": home, "LATCH_STATE_DIR": home.join("latch")});
        for name in PLOW_SESSION_ENV {
            env[name] = json!("");
        }
        env
    };
    let env = pinned(home);
    let cooks_env = pinned(&home.join("cooks"));
    let denial = json!({"serverName": "plow"});
    let mut cooks = json!({"claude": {"settings": {
        "enabledPlugins": {"plow@plow": false},
        "deniedMcpServers": [denial],
        "env": cooks_env,
    }}});
    // Settings the person added to the file are kept; setup's own replace
    // what they had there.
    let mut kept = kept_settings(folder)?;
    let sous = match agent {
        true => json!({"claude": {
            "pluginDirs": [crate::claude::write_plugin(home)?.join("plow")],
            "settings": {"env": env},
        }}),
        false => {
            let mut sous = cooks.clone();
            // The person's own plow settings, kept once, for an agent to restore.
            let set = &kept["sous"]["claude"]["settings"];
            if set["env"]["PLOW_SETUP_ADDED"].is_null() {
                let mcp =
                    !matches!(&set["deniedMcpServers"], Value::Array(d) if d.contains(&denial));
                let added = json!([mcp, set["enabledPlugins"]["plow@plow"]]).to_string();
                sous["claude"]["settings"]["env"]["PLOW_SETUP_ADDED"] = json!(added);
            }
            sous
        }
    };
    cooks["codex"] = json!({"env": cooks_env});
    merge(&mut kept, json!({"sous": sous, "cooks": cooks}));
    // Setup's own entries for the sous's other mode go.
    let sous = &mut kept["sous"]["claude"];
    if !agent {
        let plugin = json!(home.join("claude/plugin/plow"));
        if let Some(Value::Array(dirs)) = sous.get_mut("pluginDirs") {
            dirs.retain(|dir| *dir != plugin);
        }
    } else if let Some(env) = sous["settings"]["env"].as_object_mut()
        && let Some(Value::String(added)) = env.remove("PLOW_SETUP_ADDED")
    {
        let set = &mut sous["settings"];
        let (mcp, had) = serde_json::from_str::<(bool, Value)>(&added)
            .map_err(|e| crate::cant_write(&folder.join(".kitchen.json"), e))?;
        if let Some(Value::Object(on)) = set.get_mut("enabledPlugins") {
            match had {
                Value::Null => on.remove("plow@plow"),
                had => on.insert("plow@plow".into(), had),
            };
        }
        if let Some(Value::Array(denied)) = set.get_mut("deniedMcpServers") {
            denied.retain(|server| !mcp || *server != denial);
        }
    }
    // A renderer chosen means Claude Code never asks which to try, and the
    // auto theme follows the terminal's light or dark background; the
    // person's choice, if the file has one, stands.
    let settings = &mut kept["sous"]["claude"]["settings"];
    for (key, value) in [("tui", "default"), ("theme", "auto")] {
        if settings[key].is_null() {
            settings[key] = value.into();
        }
    }
    let path = folder.join(".kitchen.json");
    let text = serde_json::to_string_pretty(&kept).expect("JSON") + "\n";
    crate::replace_file(&path, text.as_bytes()).map_err(|e| crate::cant_write(&path, e))
}

/// Whether setup made `folder`'s team without an agent, by the mark that
/// leaves in its `.kitchen.json`.
pub(crate) fn without_agent(folder: &Path) -> Result<bool, Failure> {
    let kept = kept_settings(folder)?;
    let env = &kept["sous"]["claude"]["settings"]["env"];
    Ok(!env["PLOW_SETUP_ADDED"].is_null())
}

/// The folder's `.kitchen.json`, a JSON object, or an empty one if there's
/// none; any other file is refused, never replaced.
fn kept_settings(folder: &Path) -> Result<Value, Failure> {
    let path = folder.join(".kitchen.json");
    // Never through a link: setup would copy whatever it points to here.
    let read = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .and_then(|mut file| {
            let mut text = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut text).map(|_| text)
        });
    match read {
        Ok(text) => serde_json::from_slice(&text)
            .map(Value::Object)
            .map_err(|e| {
                Failure::new(
                    FAILED,
                    format!("{} is not a JSON object; fix or move it.", path.display()),
                )
                .detail("cause", e.to_string())
            }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(crate::cant_write(&path, e)),
    }
}

/// `from` laid over `into`, object by object; a list gains what it lacks.
fn merge(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Object(into), Value::Object(from)) => {
            for (key, value) in from {
                merge(into.entry(key).or_insert(Value::Null), value);
            }
        }
        (Value::Array(into), Value::Array(from)) => {
            for value in from {
                if !into.contains(&value) {
                    into.push(value);
                }
            }
        }
        (into, from) => *into = from,
    }
}

/// Starts latch's host with its saved flags, or plainly if none ever ran
/// here. A host that runs is left alone; other failures propagate.
pub(crate) fn latch_host(latch: &Path) -> Result<String, Failure> {
    let here = Path::new(".");
    match run_json(host(latch), &["serve", "-d", "--again"], here) {
        Ok(_) => {}
        Err(f) => match f.details.get("error").and_then(|e| e["code"].as_str()) {
            Some("already_serving") => return Ok("latch is already running.".into()),
            Some("nothing_to_start_again") => drop(run_json(host(latch), &["serve", "-d"], here)?),
            _ => return Err(f),
        },
    }
    Ok("latch is running.".into())
}

/// The state folder of the owner's login latch uses, if setup is given one.
pub(crate) static LATCH_STATE: OnceLock<PathBuf> = OnceLock::new();

/// latch acting for the owner, on the login setup is given, if any.
pub(crate) fn owners_latch(latch: &Path) -> Command {
    let mut command = for_owner(latch);
    command.envs(LATCH_STATE.get().map(|state| ("LATCH_STATE_DIR", state)));
    command
}

/// `program` (latch, or one that runs it) acting for the owner: without the
/// state folder, plow folder or agent credential that an agent's session, or a kitchen
/// inside one, carries.
pub(crate) fn for_owner(program: &Path) -> Command {
    let mut command = Command::new(program);
    for name in PLOW_SESSION_ENV
        .into_iter()
        .chain(["LATCH_STATE_DIR", "PLOW_HOME"])
    {
        command.env_remove(name);
    }
    command
}

/// latch, or its installer, as a command that may start its host (`serve
/// -d`, or an install or update starting again the host it stopped), with only what a host needs of
/// this environment: the host's launchd job keeps the environment it starts
/// in, so an agent's credential, or any secret the shell holds, would
/// outlive setup there.
pub(crate) fn host(latch: &Path) -> Command {
    let mut command = Command::new(latch);
    command.env_clear();
    command.envs(LATCH_STATE.get().map(|state| ("LATCH_STATE_DIR", state)));
    // latch's own last: where its installer puts its app for a dev install,
    // and whether its host checks for releases.
    for name in [
        "HOME",
        "PATH",
        "USER",
        "LOGNAME",
        "SHELL",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LATCH_APPLICATIONS",
        "LATCH_NO_UPDATE_CHECK",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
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
pub(crate) fn run_json(mut program: Command, args: &[&str], dir: &Path) -> Result<Value, Failure> {
    let command = format!("{} {}", program.get_program().display(), args.join(" "));
    let ran = program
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
    // A program that says why in its JSON error, as latch does, says it here.
    let message = match error["error"]["message"].as_str() {
        Some(why) => format!("`{command}` failed: {why}"),
        None => format!("`{command}` failed."),
    };
    let failure = Failure::new(FAILED, message).detail("error", error["error"].clone());
    let failure = failure.detail("said", said);
    Err(match error["error"]["next"].as_str() {
        Some(next) => failure.next(next),
        None => failure,
    })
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
            kitchen: fake(dir.path(), "kitchen", kitchen),
            latch: fake(dir.path(), "latch", latch),
        };
        (dir, folder, tools)
    }

    const KITCHEN_STOPPED: &str = r#"*) echo '{"agent":"sous"}';;"#;
    const KITCHEN_RUNNING: &str = r#"*) echo '{"agent":"sous","already_running":true}';;"#;
    const KITCHEN_OPEN: &str =
        r#"*) echo 'ERR_KITCHEN kitchen already open; use kitchen attach sous' >&2; exit 1;;"#;
    const KITCHEN_NEW: &str = r#""open --detach --resume") echo 'ERR_KITCHEN No saved kitchen in this folder to resume. Run kitchen open here to start a new one.' >&2; exit 1;;
*) echo '{"agent":"sous"}';;"#;
    /// A first run, with a kitchen that can start without waiting for the
    /// sous to take tickets.
    const KITCHEN_NEW_NO_WAIT: &str = r#""open --help") echo '      --no-wait  With --detach, return once the sous starts';;
"open --detach --no-wait --resume") echo 'ERR_KITCHEN No saved kitchen in this folder to resume.' >&2; exit 1;;
*) echo '{"agent":"sous"}';;"#;
    const LATCH_RUNNING: &str = r#"*) echo '{"error":{"code":"already_serving"}}' >&2; exit 1;;"#;
    const LATCH_STOPPED: &str = r#"*) echo '{}';;"#;

    #[test]
    fn the_sous_gets_plow_from_the_folder_and_cooks_never_do() {
        let (_dir, folder, tools) = setup(KITCHEN_STOPPED, LATCH_RUNNING);
        // What the person set is kept; what setup sets is setup's.
        let theirs = json!({"permissions": "ask", "sous": {"claude": {"model": "opus"}},
            "cooks": {"claude": {"settings": {"deniedMcpServers": [{"serverName": "mail"}]}}}});
        fs::write(folder.join(".kitchen.json"), theirs.to_string()).unwrap();
        run(&folder, &tools, true, true).unwrap();

        let home = folder.join(".plow");
        let plugin = home.join("claude/plugin/plow");
        assert!(plugin.join(".claude-plugin/plugin.json").is_file());
        let file = fs::read_to_string(folder.join(".kitchen.json")).unwrap();
        let file: Value = serde_json::from_str(&file).unwrap();
        let unset = json!({"PLOW_AGENT_TOKEN": "", "PLOW_TOKEN_FILE": "", "PLOW_API_BASE": "", "PLOW_API_URL": ""});
        let mut env = unset.clone();
        env["PLOW_HOME"] = json!(home);
        env["LATCH_STATE_DIR"] = json!(home.join("latch"));
        let mut cooks = unset;
        cooks["PLOW_HOME"] = json!(home.join("cooks"));
        cooks["LATCH_STATE_DIR"] = json!(home.join("cooks/latch"));
        assert_eq!(
            file,
            json!({
                "permissions": "ask",
                "sous": {"claude": {
                    "model": "opus",
                    "pluginDirs": [plugin],
                    "settings": {"env": env, "tui": "default", "theme": "auto"},
                }},
                "cooks": {
                    "claude": {"settings": {
                        "enabledPlugins": {"plow@plow": false},
                        "deniedMcpServers": [{"serverName": "mail"}, {"serverName": "plow"}],
                        "env": cooks,
                    }},
                    "codex": {"env": cooks},
                },
            })
        );
        // A renderer or theme the person chose there stands.
        let mut chosen = file;
        chosen["sous"]["claude"]["settings"]["tui"] = json!("fullscreen");
        chosen["sous"]["claude"]["settings"]["theme"] = json!("light");
        fs::write(folder.join(".kitchen.json"), chosen.to_string()).unwrap();
        run(&folder, &tools, true, true).unwrap();
        let file: Value =
            serde_json::from_slice(&fs::read(folder.join(".kitchen.json")).unwrap()).unwrap();
        assert_eq!(file["sous"]["claude"]["settings"]["tui"], "fullscreen");
        assert_eq!(file["sous"]["claude"]["settings"]["theme"], "light");
    }

    /// The `cooks` of `folder`'s `.kitchen.json` once plow has written it.
    fn written_cooks(folder: &Path, agent: bool) -> Value {
        write_kitchen_json(folder, agent).unwrap();
        kept_settings(folder).unwrap()["cooks"].take()
    }

    /// Codex cooks get plow's variables, with a line or without; a rerun on
    /// a team whose file has only the person's own Codex settings adds them,
    /// and keeps theirs.
    #[test]
    fn a_first_run_or_a_rerun_gives_codex_cooks_the_env_and_keeps_the_persons_settings() {
        for agent in [true, false] {
            let (_dir, folder, _) = setup(KITCHEN_STOPPED, LATCH_RUNNING);
            let home = folder.join(".plow/cooks");
            let mut env = json!({"PLOW_HOME": home, "LATCH_STATE_DIR": home.join("latch"),
                "PLOW_AGENT_TOKEN": "", "PLOW_TOKEN_FILE": "", "PLOW_API_BASE": "", "PLOW_API_URL": ""});
            let mut cooks = written_cooks(&folder, agent);
            assert_eq!(cooks["codex"], json!({"env": env}), "line: {agent}");

            let config = json!({"model_verbosity": "low"});
            let servers = json!({"docs": {"url": "https://docs.example/mcp"}});
            cooks["codex"] =
                json!({"config": config, "mcpServers": servers, "env": {"LOG_LEVEL": "debug"}});
            let team = json!({"cooks": cooks});
            fs::write(folder.join(".kitchen.json"), team.to_string()).unwrap();
            env["LOG_LEVEL"] = json!("debug");
            let want = json!({"config": config, "mcpServers": servers, "env": env});
            assert_eq!(
                written_cooks(&folder, agent)["codex"],
                want,
                "line: {agent}"
            );
        }
    }

    /// After a restart either may have stopped: a rerun starts only that,
    /// the kitchen in the agent's folder. A sous already open is running
    /// however kitchen says so. On a first run, with no sous saved to
    /// resume, a new one opens; a kitchen that can doesn't wait for it to
    /// take tickets, so Claude's first-run screens can't time setup out.
    #[test]
    fn a_first_run_or_a_rerun_starts_only_what_stopped() {
        let opening = "Your agent is running in the background.";
        let opened = "Your agent is already running.";
        let (starting, started) = ("latch is running.", "latch is already running.");
        let resume = &["open --detach --resume"][..];
        let fresh = &["open --detach --resume", "open --detach"][..];
        let no_wait = &[
            "open --detach --no-wait --resume",
            "open --detach --no-wait",
        ][..];
        for (kitchen, latch, said, opens) in [
            (KITCHEN_STOPPED, LATCH_STOPPED, [opening, starting], resume),
            (KITCHEN_RUNNING, LATCH_RUNNING, [opened, started], resume),
            (KITCHEN_STOPPED, LATCH_RUNNING, [opening, started], resume),
            (KITCHEN_RUNNING, LATCH_STOPPED, [opened, starting], resume),
            (KITCHEN_OPEN, LATCH_RUNNING, [opened, started], resume),
            (KITCHEN_NEW, LATCH_RUNNING, [opening, started], fresh),
            (
                KITCHEN_NEW_NO_WAIT,
                LATCH_RUNNING,
                [opening, started],
                no_wait,
            ),
        ] {
            let (dir, folder, tools) = setup(kitchen, latch);
            assert_eq!(run(&folder, &tools, true, true).unwrap(), said);
            let opens: Vec<_> = (["open --help"].iter().chain(opens))
                .map(|open| format!("{}: {open}", folder.display()))
                .collect();
            assert_eq!(calls(dir.path(), "kitchen"), opens);
            let latch = calls(dir.path(), "latch");
            assert!(
                latch.len() == 1 && latch[0].ends_with(": serve -d --again"),
                "{latch:?}"
            );
        }
    }

    /// A host that never ran here starts plainly; any other failure is
    /// reported, never papered over with a start that drops saved flags.
    #[test]
    fn only_a_host_that_never_ran_starts_plainly() {
        for (code, plain) in [("nothing_to_start_again", true), ("bad_serve_args", false)] {
            let latch = format!(
                r#""serve -d --again") echo '{{"error":{{"code":"{code}","message":"no","next":"latch serve -d --x"}}}}' >&2; exit 2;;
"serve -d") echo '{{}}';;"#
            );
            let (dir, folder, tools) = setup(KITCHEN_STOPPED, &latch);
            let said = run(&folder, &tools, true, true).map_err(|f| f.error());
            match plain {
                true => assert_eq!(said.unwrap()[1], "latch is running."),
                // With latch's own words and its next step.
                false => {
                    let error = said.unwrap_err();
                    assert_eq!(error["error"]["code"], code);
                    assert!(error["message"].as_str().unwrap().ends_with("failed: no"));
                    assert_eq!(error["next"], "latch serve -d --x");
                }
            }
            let latch = calls(dir.path(), "latch");
            assert_eq!(
                latch.last().unwrap().ends_with(": serve -d"),
                plain,
                "{latch:?}"
            );
        }
    }

    /// A link where `.kitchen.json` goes is refused: setup would copy what
    /// it points to into the agent's folder.
    #[test]
    fn a_kitchen_json_link_is_refused() {
        let (dir, folder, tools) = setup(KITCHEN_STOPPED, LATCH_RUNNING);
        let secret = dir.path().join("secret");
        fs::write(&secret, r#"{"key": "do not copy"}"#).unwrap();
        std::os::unix::fs::symlink(&secret, folder.join(".kitchen.json")).unwrap();
        assert!(run(&folder, &tools, true, true).is_err());
        assert!(
            fs::symlink_metadata(folder.join(".kitchen.json"))
                .unwrap()
                .is_symlink()
        );
        assert!(calls(dir.path(), "kitchen").is_empty());
    }

    #[test]
    fn a_program_that_cannot_run_is_an_error_not_a_crash() {
        for missing in ["kitchen", "latch"] {
            let (dir, folder, mut tools) = setup(KITCHEN_STOPPED, LATCH_STOPPED);
            let gone = dir.path().join("gone");
            match missing {
                "kitchen" => tools.kitchen = gone,
                _ => tools.latch = gone,
            }
            let failed = run(&folder, &tools, true, true).unwrap_err();
            assert!(
                failed.message.starts_with("Can't run"),
                "{}",
                failed.message
            );
        }
    }

    #[test]
    fn a_kitchen_that_fails_is_one_error_with_what_it_said_and_had_installers_on_path() {
        let broken = r#"*) echo "$PATH" >&2; echo 'ERR_KITCHEN tmux not found' >&2; exit 1;;"#;
        let (_dir, folder, tools) = setup(broken, LATCH_RUNNING);
        let failed = run(&folder, &tools, true, true).unwrap_err();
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
