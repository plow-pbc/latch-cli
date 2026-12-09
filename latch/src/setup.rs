//! `latch setup`: one pass, at a terminal, through what a new machine
//! needs: a login, Google, on macOS Messages and Contacts, the device rule
//! (what its agents are always denied), a running host, and last, if the
//! owner wants one, an agent of theirs that answers texts in Claude Code on
//! this machine. None of the steps before the host needs one running. It is
//! thin: every step runs an existing command (and says which), so a person
//! can do any step by hand later. Each step first looks
//! whether it is done already and then skips it, so setup can be run again
//! at any time. Skipping or failing a step never stops the next one;
//! Ctrl-C stops setup, at any step.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::failure::{Failure, code};
use crate::gate::rules::Store;
use crate::state::StateDir;

/// How often, and how long, the Full Disk Access step checks again.
#[cfg(target_os = "macos")]
const RECHECK_EVERY: Duration = Duration::from_secs(2);
#[cfg(target_os = "macos")]
const RECHECK_FOR: Duration = Duration::from_secs(180);

/// How often a Google sign-in's wait looks at what was typed.
const TYPED_EVERY: Duration = Duration::from_millis(100);

/// The whole setup, or with `agent_only` its last step alone
/// (`latch setup agent`).
pub fn run(state_dir: Option<PathBuf>, agent_only: bool) -> ExitCode {
    let mut setup = Setup {
        latch: latch_program(),
        state_dir,
        input: None,
    };
    stop_on_ctrl_c();
    if agent_only {
        setup.agent(true);
        return ExitCode::SUCCESS;
    }
    say("Setting up latch. Each step runs a command; you can run it yourself later.");
    if setup.log_in() {
        setup.google();
        #[cfg(target_os = "macos")]
        setup.messages_and_contacts();
        setup.rules();
        setup.start();
        setup.agent(false);
    }
    say("Done. Run `latch setup` again any time.");
    ExitCode::SUCCESS
}

/// Setup's device-rule step alone, as an update runs it with `latch`, the
/// program it just replaced: asked only when the owner never answered, and
/// only on the owner's own login.
pub fn device_rule(latch: PathBuf, state_dir: Option<PathBuf>) {
    let mut setup = Setup {
        latch,
        state_dir,
        input: None,
    };
    setup.rules();
}

/// The latch this setup runs its commands with: itself.
/// `LATCH_SETUP_LATCH` names another, for tests.
pub fn latch_program() -> PathBuf {
    std::env::var_os("LATCH_SETUP_LATCH")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("latch"))
}

struct Setup {
    latch: PathBuf,
    state_dir: Option<PathBuf>,
    /// Started at the first question, after `latch login`: login asks its
    /// own questions at this terminal, and a reader started earlier would
    /// take its answers.
    input: Option<Input>,
}

/// What a latch command printed, read as JSON: on stdout if it worked, its
/// error on stderr if it did not.
struct Ran {
    ok: bool,
    json: Value,
}

impl Ran {
    /// A command that answers as latch does: JSON, on stdout if it worked,
    /// its error on stderr if it did not.
    fn read(output: std::io::Result<Output>) -> Ran {
        match output {
            Ok(output) => {
                let printed = if output.status.success() {
                    &output.stdout
                } else {
                    &output.stderr
                };
                // The last line: anything before it is a person's text.
                let json = String::from_utf8_lossy(printed)
                    .lines()
                    .rev()
                    .find_map(|line| serde_json::from_str(line).ok())
                    .unwrap_or(Value::Null);
                Ran {
                    ok: output.status.success(),
                    json,
                }
            }
            Err(err) => Ran {
                ok: false,
                json: json!({"error": {"message": err.to_string()}}),
            },
        }
    }
}

/// How a Google sign-in at this terminal ended.
enum SignIn {
    /// The enable printed its result: Google is on.
    On,
    /// The wait was stopped (`s`) before the enable was sent.
    Skipped,
    /// Anything else: the `error` line, if the command printed one.
    Failed(Value),
}

impl Setup {
    /// `latch ARGS…` on this state folder, for its JSON answer.
    fn latch(&self, args: &[&str]) -> Ran {
        Ran::read(self.command(args).stdin(Stdio::null()).output())
    }

    fn input(&mut self) -> &Input {
        self.input.get_or_insert_with(Input::start)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.latch);
        if let Some(dir) = &self.state_dir {
            command.arg("--state-dir").arg(dir);
        }
        // Setup is about this machine, never another host.
        command.env_remove("LATCH_HOST").args(args);
        command
    }

    /// `latch status --local`.
    fn local(&self) -> Value {
        self.latch(&["status", "--local"]).json
    }

    /// Step 1: a login, by text at this terminal.
    fn log_in(&mut self) -> bool {
        let local = self.local();
        if !local["login"].is_null() {
            let name = local["this_machine"]["name"].as_str().unwrap_or_default();
            done(&format!("Logged in as {name}."));
            return true;
        }
        step("Log in", "latch login");
        // Its questions, a login by text's screen and what went wrong are
        // the person's, at this terminal; setup goes by its exit status. A
        // login that asked no one answers JSON, read for the name.
        let login = self
            .command(&["login"])
            .stdin(Stdio::inherit())
            .stderr(Stdio::inherit())
            .output();
        if let Ok(output) = login
            && output.status.success()
        {
            let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
            if let Some(name) = answer["peer"]["name"].as_str() {
                done(&format!("Logged in as {name}."));
            }
            return true;
        }
        say(
            "Not logged in, so the other steps wait: run `latch setup` again once `latch login` works.",
        );
        false
    }

    /// A connector's state, as this machine's `status --local` lists it.
    fn plugin_state(&self, name: &str) -> Option<String> {
        self.local()["plugins"]
            .as_array()?
            .iter()
            .find(|plugin| plugin["name"] == name)
            .and_then(|plugin| plugin["state"].as_str())
            .map(String::from)
    }

    /// Step 2: Google, through Plow, then as many more accounts as the
    /// owner chooses to add.
    fn google(&mut self) {
        if self.plugin_state("google").as_deref() != Some("enabled") {
            if !self.input().yes("Connect Google? [Y/n] ", true) {
                say("Skipped; later: `latch plugins enable google`.");
                return;
            }
            let enable = "latch plugins enable google";
            step("Connect Google", enable);
            match self.sign_in(false) {
                SignIn::On => {}
                SignIn::Skipped => {
                    say(&format!(
                        "Stopped waiting for Google. Continuing setup.\nConnect later: {enable}"
                    ));
                    return;
                }
                SignIn::Failed(error) => {
                    failed(&error, enable);
                    return;
                }
            }
        }
        done("Google is connected.");
        let add = "latch plugins enable google --add-account";
        while self
            .input()
            .yes("Add another Google account? [y/N] ", false)
        {
            step("Add a Google account", add);
            match self.sign_in(true) {
                SignIn::On => done("Another Google account is connected."),
                // A sign-in started in a browser may still add one.
                SignIn::Skipped => {
                    say(&format!(
                        "Stopped waiting for another Google account. Google stays on. Continuing \
                         setup.\nAdd one later: {add}"
                    ));
                    return;
                }
                SignIn::Failed(error) => {
                    failed(&error, add);
                    return;
                }
            }
        }
    }

    /// `latch plugins enable google`, with `--add-account` when `adding`,
    /// read as its `--events`: setup shows the sign-in link itself and owns
    /// what is typed while the command waits for the account. `s` then
    /// Enter stops the wait (closing the command's stdin does), any other
    /// line is dropped, and once the wait is over nothing typed during it,
    /// not even half a line, is left to answer a later question. Ctrl-C
    /// stops the command and setup alike.
    fn sign_in(&mut self, adding: bool) -> SignIn {
        let mut args = vec!["plugins", "enable", "google"];
        if adding {
            args.push("--add-account");
        }
        args.push("--events");
        let spawned = self
            .command(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Its failure is an `error` line too.
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(err) => {
                return SignIn::Failed(serde_json::json!({"error": {"message": err.to_string()}}));
            }
        };
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout is piped");
        let (lines, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                let event: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if lines.send(event).is_err() {
                    break;
                }
            }
        });
        let input = self.input();
        let mut waiting = false;
        let mut ended = Value::Null;
        loop {
            match events.recv_timeout(TYPED_EVERY) {
                Ok(event) if event["type"] == "link" => {
                    let url = event["url"].as_str().unwrap_or_default();
                    crate::plugins::connect::show_link(url, waiting, adding, None);
                    if !waiting {
                        let skip = if adding {
                            "stop waiting for another Google account"
                        } else {
                            "skip Google"
                        };
                        say(&format!(
                            "Waiting for Google sign-in, up to 5 minutes.\nType s and press \
                             Enter to {skip} and continue setup.\nPress Ctrl-C to stop setup."
                        ));
                    }
                    waiting = true;
                }
                Ok(event) if event["type"] == "result" || event["type"] == "error" => {
                    ended = event;
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                // The command has ended.
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if waiting {
                while let Ok(line) = input.0.try_recv() {
                    if line.eq_ignore_ascii_case("s") {
                        drop(stdin.take());
                    }
                }
            }
        }
        let _ = child.wait();
        if waiting {
            input.forget_typed();
        }
        match ended["type"].as_str() {
            Some("result") => SignIn::On,
            Some(_) if ended["error"]["code"] == "google_connect_cancelled" => SignIn::Skipped,
            // Any other failure, or a stop after the enable was sent
            // (`outcome_unknown`), says what it says.
            _ => SignIn::Failed(ended),
        }
    }

    /// Step 3: Messages and Contacts: Full Disk Access for the app the host
    /// runs in, checked as that app again and again while the owner turns it
    /// on, so neither Enter nor a restart is needed.
    #[cfg(target_os = "macos")]
    fn messages_and_contacts(&mut self) {
        let names = ["messages", "contacts"];
        let mut pending: Vec<&str> = names
            .into_iter()
            .filter(|name| self.plugin_state(name).as_deref() != Some("enabled"))
            .collect();
        if pending.is_empty() {
            done("Messages and Contacts are on.");
            return;
        }
        if !self
            .input()
            .yes("Enable Messages and Contacts on this Mac? [y/N] ", false)
        {
            say("Skipped; later: `latch plugins enable messages` (and contacts).");
            return;
        }
        let mut shown = false;
        let started = Instant::now();
        loop {
            pending.retain(|name| {
                let command = format!("latch plugins enable {name}");
                let enabled = self.latch(&["plugins", "enable", name]);
                if enabled.ok {
                    done(&format!("{} is on ({command}).", title(name)));
                    return false;
                }
                // Only a missing grant is worth waiting for; any other
                // failure is this connector's to retry later.
                let error = &enabled.json["error"];
                if error["access"] != "not_granted" {
                    failed(&enabled.json, &command);
                    return false;
                }
                if !shown {
                    shown = true;
                    show_grant(error);
                }
                true
            });
            if pending.is_empty() {
                return;
            }
            if started.elapsed() >= RECHECK_FOR {
                say(
                    "Not granted yet; finish later with `latch plugins enable messages` (and contacts).",
                );
                return;
            }
            if self.input().skip_within(RECHECK_EVERY) {
                say("Skipped; finish later with `latch plugins enable messages` (and contacts).");
                return;
            }
        }
    }

    /// Step 4: the device rule, what agents are always denied, when the
    /// owner never answered; the owner's to set, so not for an agent's
    /// login. A blank answer denies nothing and is saved as an answer.
    fn rules(&mut self) {
        if self.local()["login"]["kind"] != "device" {
            return;
        }
        let shown = self.latch(&["rules", "show"]);
        if !shown.ok {
            failed(&shown.json, "latch rules show");
            return;
        }
        if !shown.json["device_rule"].is_null() {
            done("Your device rule is set: `latch rules show` shows it.");
            return;
        }
        say(
            "Your agents act unless they'd send your data somewhere unrelated or stray from what you've said. Name anything they must never do on this machine, whatever a message says (such as \"Never pay anyone or delete my photos\"), or leave it blank for nothing. Reads are never judged, so this covers what they do, not what they read.",
        );
        let answer = self.input().answer("Always deny: ");
        let args = ["rules", "set", "--revision", "none", answer.as_str()];
        step(
            "Set the device rule",
            "latch rules set --revision none TEXT",
        );
        let set = self.latch(&args);
        if !set.ok {
            failed(&set.json, "latch rules set");
        } else if answer.trim().is_empty() {
            done("Nothing is always denied; change it with `latch rules edit`.");
        } else {
            done("Saved; change it with `latch rules edit`.");
        }
    }

    /// Step 5, last: a running host, if the owner wants one now. `--again`
    /// once a host ran here, so it keeps the flags its owner gave it
    /// (`--deny-exec`).
    fn start(&mut self) {
        if self.local()["this_machine"]["hosting"]["ready"] == true {
            done("latch is running.");
            return;
        }
        if !self.input().yes("Start latch now? [Y/n] ", true) {
            say(
                "Not started; later: `latch serve`, or `latch serve -d` to run it in the background.",
            );
            return;
        }
        let args = match StateDir::new(self.state_dir.clone()) {
            Ok(state) => start_args(&state),
            Err(_) => vec!["serve", "-d"],
        };
        let command = format!("latch {}", args.join(" "));
        step("Start latch", &command);
        let started = self.latch(&args);
        if started.ok {
            done("latch is running.");
        } else {
            failed(&started.json, &command);
        }
    }

    /// Step 6, last: an agent of the owner's that answers their texts in
    /// Claude Code on this machine. Offered once, while it has no
    /// credential in `~/.plow/agent.env`; `latch setup agent` (`asked`) goes
    /// on to its folder either way. Only the owner's own login makes one.
    fn agent(&mut self, asked: bool) {
        if self.local()["login"]["kind"] != "device" {
            if asked {
                say("An agent is made by the owner's own login: run `latch setup` first.");
            }
            return;
        }
        let credential = plow_home().join("agent.env");
        let number = if credential.exists() {
            done("Your agent's credential is in ~/.plow/agent.env.");
            if !asked {
                return;
            }
            None
        } else {
            let question = "Set up an agent that answers your texts in Claude Code here? [y/N] ";
            if !asked && !self.input().yes(question, false) {
                say("Skipped; later: `latch setup agent`.");
                return;
            }
            let Some(number) = self.new_agent(&credential) else {
                return;
            };
            Some(number)
        };
        let Some(plow) = self.plow() else { return };
        if on_path("claude").is_none() {
            say("Claude Code isn't installed: install it, then run `latch setup agent` to finish.");
            return;
        }
        let answer = self.input().answer("The agent's folder [~/agent]: ");
        let folder = match answer.as_str() {
            "" => home().join("agent"),
            typed => match typed.strip_prefix("~/") {
                Some(under) => home().join(under),
                None => PathBuf::from(typed),
            },
        };
        if let Err(err) = std::fs::create_dir_all(&folder) {
            eprintln!("✗ Can't make {}: {err}", folder.display());
            return;
        }
        let shown = folder.display();
        let kitchen = on_path("kitchen").is_some()
            && self
                .input()
                .yes("Run the agent as kitchen's sous there? [y/N] ", false);
        let start = if kitchen {
            if !self.plow_for_kitchen(&plow, &folder) {
                return;
            }
            format!("cd {shown} && kitchen open")
        } else {
            let install = "plow install claude --scope local";
            step("Add plow to Claude Code in that folder", install);
            let ran = Ran::read(
                Command::new(&plow)
                    .args(["install", "claude", "--scope", "local"])
                    .current_dir(&folder)
                    .stdin(Stdio::null())
                    .output(),
            );
            if !ran.ok {
                failed(&ran.json, &format!("cd {shown} && {install}"));
                return;
            }
            done("plow is in Claude Code in that folder, and only there.");
            format!("cd {shown} && claude")
        };
        let line = number.unwrap_or_else(|| "its line".into());
        say(&format!(
            "Start your agent: {start}, and leave it running. Then text {line} from your phone."
        ));
    }

    /// The agent itself, on a free line the owner picks, with the name they
    /// give it: its phone number once made.
    fn new_agent(&mut self, credential: &Path) -> Option<String> {
        let lines = self.latch(&["agents", "lines"]);
        if !lines.ok {
            failed(&lines.json, "latch agents lines");
            return None;
        }
        let free: Vec<&Value> = lines.json["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|line| line["available"] == true)
            .collect();
        if free.is_empty() {
            say("No phone line is free for a new agent: `latch agents lines` lists them.");
            return None;
        }
        say("Free lines:");
        for (n, line) in free.iter().enumerate() {
            let number = line["number"].as_str().unwrap_or_default();
            match line["name"].as_str() {
                Some(name) => say(&format!("  {}) {number} ({name})", n + 1)),
                None => say(&format!("  {}) {number}", n + 1)),
            }
        }
        let picked = self.input().answer("Line [1]: ");
        let line = match picked.as_str() {
            "" => Some(free[0]),
            typed => typed
                .parse::<usize>()
                .ok()
                .and_then(|n| free.get(n.checked_sub(1)?).copied()),
        };
        let Some(line) = line else {
            say(&format!(
                "There's no line {picked}; run `latch setup agent` to pick again."
            ));
            return None;
        };
        let name = self.input().answer("The agent's name: ");
        if name.is_empty() {
            say("No name, so no agent; later: `latch setup agent`.");
            return None;
        }
        let number = line["number"].as_str().unwrap_or_default().to_string();
        let uid = line["uid"].as_str().unwrap_or_default();
        let file = credential.to_string_lossy();
        step(
            "Create the agent",
            "latch agents new --own --name NAME --line LINE --credential-file ~/.plow/agent.env",
        );
        let args = [
            "agents",
            "new",
            "--own",
            "--name",
            &name,
            "--line",
            uid,
            "--credential-file",
            &file,
        ];
        let created = self.latch(&args);
        if !created.ok {
            failed(&created.json, "latch setup agent");
            return None;
        }
        done(&format!("{name} answers texts on {number}."));
        Some(number)
    }

    /// The installed plow, installed now if it isn't yet.
    fn plow(&self) -> Option<PathBuf> {
        if let Some(plow) = installed_plow() {
            return Some(plow);
        }
        step("Install plow", PLOW_INSTALL);
        let ran = Command::new("sh")
            .args(["-c", PLOW_INSTALL])
            .stdin(Stdio::null())
            .status();
        match installed_plow() {
            Some(plow) if ran.is_ok_and(|status| status.success()) => {
                done("plow is installed.");
                Some(plow)
            }
            _ => {
                eprintln!("✗ plow didn't install.\n  Try again later: {PLOW_INSTALL}");
                None
            }
        }
    }

    /// plow for kitchen's sous in `folder` and no other session there: its
    /// plugin and MCP server in the sous's block of the folder's
    /// `.kitchen.json`, and nothing registered with Claude Code, so a cook
    /// hired there never has plow, whenever it was hired.
    fn plow_for_kitchen(&self, plow: &Path, folder: &Path) -> bool {
        step(
            "Add plow to kitchen's sous there",
            "plow install claude --scope none, then .kitchen.json",
        );
        if let Err(json) = write_plow_plugin(plow) {
            failed(&json, "latch setup agent");
            return false;
        }
        let plugin = plow_home().join("claude").join("plugin").join("plow");
        if let Err(why) = sous_gets_plow(folder, &plugin, plow) {
            eprintln!("✗ {why}\n  Try again later: latch setup agent");
            return false;
        }
        done("plow is in .kitchen.json for kitchen's sous there; cooks don't get it.");
        true
    }
}

/// Installs the newest plow into ~/.local/bin, checking its signature.
const PLOW_INSTALL: &str = "curl -fsSL https://releases.plow.co/latch-cli/plow/install.sh | sh";

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// plow's own folder, where it reads the agent's credential and keeps its
/// plugin for Claude Code.
fn plow_home() -> PathBuf {
    home().join(".plow")
}

/// The program `name` resolves to on PATH.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// plow on PATH, or where its installer puts it.
fn installed_plow() -> Option<PathBuf> {
    on_path("plow").or_else(|| {
        let installed = home().join(".local/bin/plow");
        installed.is_file().then_some(installed)
    })
}

/// Writes plow's plugin into `~/.plow/claude/plugin`, registering nothing.
// TODO: run `plow install claude --scope none`, which writes the plugin and
// registers nothing, once plow has it. Until then a local-scope install in
// a throwaway folder, taken out again, leaves the same files behind.
fn write_plow_plugin(plow: &Path) -> Result<(), Value> {
    let scratch =
        tempfile::tempdir().map_err(|err| json!({"error": {"message": err.to_string()}}))?;
    for action in ["install", "uninstall"] {
        let ran = Ran::read(
            Command::new(plow)
                .args([action, "claude", "--scope", "local"])
                .current_dir(scratch.path())
                .stdin(Stdio::null())
                .output(),
        );
        if !ran.ok {
            return Err(ran.json);
        }
    }
    Ok(())
}

/// Puts plow's plugin and MCP server in the sous's Claude block of
/// `folder/.kitchen.json`, keeping everything else the file says.
fn sous_gets_plow(folder: &Path, plugin: &Path, plow: &Path) -> Result<(), String> {
    let path = folder.join(".kitchen.json");
    let mut file: Value = match std::fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let not_kitchens = || format!("{} isn't a .kitchen.json kitchen reads", path.display());
    let claude = file
        .as_object_mut()
        .and_then(|file| object(file, "sous"))
        .and_then(|sous| object(sous, "claude"))
        .ok_or_else(not_kitchens)?;
    let servers = object(claude, "mcpServers").ok_or_else(not_kitchens)?;
    servers.insert(
        "plow".into(),
        json!({"command": plow, "args": ["mcp", "claude"]}),
    );
    let dirs = claude
        .entry("pluginDirs")
        .or_insert(json!([]))
        .as_array_mut()
        .ok_or_else(not_kitchens)?;
    let plugin = json!(plugin);
    if !dirs.contains(&plugin) {
        dirs.push(plugin);
    }
    let text = serde_json::to_string_pretty(&file).expect("JSON") + "\n";
    std::fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))
}

/// `map[key]`, made an empty object if missing; none if it isn't one.
fn object<'a>(map: &'a mut Map<String, Value>, key: &str) -> Option<&'a mut Map<String, Value>> {
    map.entry(key).or_insert(json!({})).as_object_mut()
}

/// What starts this state folder's host in the background: with `--again`
/// once a host ran here, so it keeps the flags its owner gave it.
pub fn start_args(state: &StateDir) -> Vec<&'static str> {
    if state.path.join(crate::managed::ARGS_FILE).exists() {
        vec!["serve", "-d", "--again"]
    } else {
        vec!["serve", "-d"]
    }
}

/// Without a terminal nobody answers setup's questions: `no_terminal`,
/// whose `next` is the first step `setup --status` says is not done (its
/// command, or where to connect an account first), or `latch status` once
/// every step is.
pub fn no_terminal(status: &Status) -> Failure {
    let next = status
        .steps
        .iter()
        .filter(|step| step.state != StepState::Done)
        .find_map(|step| step.args.as_ref())
        .map(|args| format!("latch {}", args.join(" ")))
        .unwrap_or_else(|| "latch status".to_string());
    let message = "latch setup asks questions, so it needs a terminal".to_string();
    let mut failure = Failure::new(code::no_terminal, message);
    failure.next = Some(next.into());
    failure
}

/// `latch setup --status`: each step of setup, read from the state folder
/// and, for Google, from Plow (read only), so it changes nothing and needs no
/// host or terminal.
#[derive(Serialize)]
pub struct Status {
    pub steps: Vec<Step>,
}

#[derive(Serialize)]
pub struct Step {
    /// `login`, each connector this build has, `rules`, then `host`.
    pub step: &'static str,
    pub state: StepState,
    pub reason: String,
    /// The words after `latch` that do this step, while it is not done.
    pub args: Option<Vec<&'static str>>,
    /// A connector's: its owner turned it on, and its setup passed then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// A connector's: enabled, and a host is serving it now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    /// Google's: the accounts connected in Plow, when Plow said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<String>>,
    /// Google's, when none is connected: where the owner connects one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connect_url: Option<String>,
    /// Google's: the connected accounts Google wants the owner to sign in
    /// with again, when there are any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_sign_in: Option<Vec<String>>,
    /// Messages' and Contacts', with `--check-access`: whether Plow Latch
    /// has Full Disk Access (`granted`, `not_granted` or `unknown`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<&'static str>,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Done,
    /// Running `args` does it.
    Needed,
    /// Something else comes first: an earlier step, or what `reason` says.
    Blocked,
}

pub async fn status(state: &StateDir, check_access: bool) -> Result<Status, Failure> {
    use crate::plugins::{Connector, Setting};
    use StepState::{Blocked, Done, Needed};
    let local = crate::status::local(state)?;
    let access = if check_access {
        full_disk_access(state).await
    } else {
        None
    };
    let saved = crate::plugins::saved(state)?;
    let serving = local.this_machine.hosting.ready;
    // Whether Google is connected in Plow, asked only for the owner's login.
    let owner = local
        .login
        .as_ref()
        .is_some_and(|login| login.kind == "device");
    let (plow, sign_in_again) = if owner {
        match crate::plow::Plow::from_state(state) {
            Ok(plow) => {
                let connectors = plow.connectors().await;
                let connected = connectors.as_ref().is_ok_and(|c| c.gmail.connected);
                let again = if connected {
                    sign_in_again(&plow).await
                } else {
                    None
                };
                (Some(connectors), again)
            }
            Err(failure) => (Some(Err(failure)), None),
        }
    } else {
        (None, None)
    };
    let name = local.this_machine.name.as_deref().unwrap_or_default();
    let mut steps = vec![match &local.login {
        Some(_) => Step::new("login", Done, format!("Logged in as {name}."), None),
        None => Step::new(
            "login",
            Needed,
            "This machine is not logged in to Plow.".into(),
            Some(vec!["login", "--events"]),
        ),
    }];
    for &connector in Connector::ALL {
        let name = connector.name();
        let what = format!("The {} connector", title(name));
        let enabled = saved.get(&connector) == Some(&Setting::Enabled);
        let (state, reason, args) = match (&local.login, saved.get(&connector)) {
            (None, _) => (Blocked, format!("{what} needs a login first."), None),
            (Some(login), _) if login.kind != "device" => (
                Blocked,
                format!("{what} is turned on by the owner's own login, not an agent's."),
                None,
            ),
            (Some(_), Some(Setting::Enabled)) if serving => (Done, format!("{what} is on."), None),
            (Some(_), Some(Setting::Enabled)) => (
                Done,
                format!("{what} is on; agents can use it once latch is running."),
                None,
            ),
            (Some(_), Some(Setting::NeedsSetup { reason })) => (
                Blocked,
                format!("{what} needs setup: {reason}"),
                Some(vec!["plugins", "enable", name]),
            ),
            (Some(_), None) => (
                Needed,
                format!("{what} is off."),
                Some(vec!["plugins", "enable", name]),
            ),
        };
        let mut step = Step {
            enabled: Some(enabled),
            ready: Some(enabled && serving),
            ..Step::new(name, state, reason, args)
        };
        if connector == Connector::Google
            && let Some(plow) = &plow
        {
            google_in_plow(&mut step, plow, sign_in_again.as_deref());
        }
        if connector != Connector::Google {
            step.access = access;
        }
        steps.push(step);
    }
    let answered = Store::new(&state.path)
        .deny()
        .map_err(|why| Failure::new(code::rules_io, why))?
        .is_some();
    steps.push(match &local.login {
        None => Step::new(
            "rules",
            Blocked,
            "The device rule needs a login first.".into(),
            None,
        ),
        Some(login) if login.kind != "device" => Step::new(
            "rules",
            Blocked,
            "The device rule is set by the owner's own login, not an agent's.".into(),
            None,
        ),
        Some(_) if answered => Step::new("rules", Done, "Your device rule is set.".into(), None),
        Some(_) => Step::new(
            "rules",
            Needed,
            "Say what agents are always denied on this machine, or that nothing is.".into(),
            Some(vec!["rules", "edit"]),
        ),
    });
    steps.push(match (&local.login, &local.this_machine.hosting) {
        (None, _) => Step::new("host", Blocked, "latch needs a login first.".into(), None),
        (_, serve) if serve.ready => Step::new("host", Done, "latch is running.".into(), None),
        (
            _,
            crate::status::Hosting {
                blocked: Some(problem),
                ..
            },
        ) => Step::new("host", Blocked, problem.message.clone(), None),
        (_, serve) if serve.running => {
            Step::new("host", Blocked, "latch is starting.".into(), None)
        }
        _ => Step::new(
            "host",
            Needed,
            "latch is not running.".into(),
            Some(start_args(state)),
        ),
    });
    Ok(Status { steps })
}

/// Whether Plow Latch has Full Disk Access, as the host would see it: one
/// check, on the Messages folder, for Messages and Contacts alike. Nothing
/// is turned on or saved, and nothing is written in the state folder.
#[cfg(target_os = "macos")]
async fn full_disk_access(state: &StateDir) -> Option<&'static str> {
    use crate::messages::access::{self, Status};
    let dir = state.path.canonicalize().unwrap_or(state.path.clone());
    Some(
        match access::check_as_app(&dir, crate::plugins::Connector::Messages)
            .await
            .status
        {
            Status::Granted => "granted",
            Status::NotGranted => "not_granted",
            Status::Unavailable => "unknown",
        },
    )
}

/// No Full Disk Access to check off a Mac, and no step that needs it.
#[cfg(not(target_os = "macos"))]
async fn full_disk_access(_state: &StateDir) -> Option<&'static str> {
    None
}

/// The Google step for the owner, by what Plow says: none connected
/// (connect one first), connected (then the connector), or Plow could not
/// say, which is never taken for either.
/// The connected Google accounts Google wants the owner to sign in with
/// again. Only getting their credentials tells, so this does, within
/// `SIGN_IN_CHECK_WITHIN`; none when Plow could not say in time.
async fn sign_in_again(plow: &crate::plow::Plow) -> Option<Vec<String>> {
    match tokio::time::timeout(SIGN_IN_CHECK_WITHIN, plow.google_tokens()).await {
        Ok(Ok(tokens)) => Some(tokens.needs_sign_in()),
        Ok(Err(failure)) if failure.code == "google_needs_sign_in" => {
            Some(crate::google::sign_in_accounts(&failure.details))
        }
        _ => None,
    }
}

/// How long `setup --status` waits to learn whether Google wants a sign-in
/// again: it stays quick, and says nothing of it past this.
const SIGN_IN_CHECK_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

fn google_in_plow(
    step: &mut Step,
    plow: &Result<crate::plow::Connectors, Failure>,
    sign_in_again: Option<&[String]>,
) {
    use StepState::{Blocked, Needed};
    let connectors = match plow {
        Ok(connectors) => connectors,
        Err(failure) => {
            step.state = Blocked;
            step.reason = format!(
                "Plow could not say whether Google is connected: {}",
                failure.message
            );
            step.args = None;
            return;
        }
    };
    let accounts: Vec<String> = connectors
        .gmail
        .accounts
        .iter()
        .map(|account| account.account.clone())
        .collect();
    if !connectors.gmail.connected {
        let page = connectors.connections_page();
        step.state = Needed;
        step.reason = format!(
            "Google is not connected in Plow: `latch plugins enable google` signs you in, \
             or connect it at {page} first."
        );
        // Signs in and waits, reporting as JSON lines; asking mints nothing.
        step.args = Some(vec!["plugins", "enable", "google", "--events"]);
        step.connect_url = Some(page);
    } else {
        // The connector's own state stands; Plow adds who is connected, and
        // a setup that failed is worth trying again now.
        let mut reason = step.reason.chars();
        let first = reason.next().map(|c| c.to_lowercase().collect::<String>());
        step.reason = format!(
            "Google is connected in Plow ({}); {}{}",
            accounts.join(", "),
            first.unwrap_or_default(),
            reason.as_str()
        );
        if step.state == Blocked {
            step.state = Needed;
        }
        if let Some(again) = sign_in_again.filter(|again| !again.is_empty()) {
            // None of them works: signing in again is the step.
            if accounts.iter().all(|account| again.contains(account)) {
                step.state = Needed;
                step.reason = format!(
                    "Google needs you to sign in again with {}: `latch plugins enable google` \
                     signs you in.",
                    again.join(", ")
                );
                step.args = Some(vec!["plugins", "enable", "google", "--events"]);
            }
            step.needs_sign_in = Some(again.to_vec());
        }
    }
    step.accounts = Some(accounts);
}

impl Step {
    fn new(
        step: &'static str,
        state: StepState,
        reason: String,
        args: Option<Vec<&'static str>>,
    ) -> Step {
        Step {
            step,
            state,
            reason,
            args,
            enabled: None,
            ready: None,
            accounts: None,
            connect_url: None,
            needs_sign_in: None,
            access: None,
        }
    }
}

/// Opens the Full Disk Access pane and shows the app to grant it to, and
/// says what to do there.
#[cfg(target_os = "macos")]
fn show_grant(error: &Value) {
    let grant = error["grant"].as_str().unwrap_or("Plow Latch.app");
    let settings = error["settings"]
        .as_str()
        .unwrap_or(crate::messages::access::SETTINGS);
    say(&format!(
        "Turn on Full Disk Access for {grant}: drag it from the Finder window into the list in \
         System Settings, then switch it on. latch checks again every few seconds; type s and \
         Enter to skip."
    ));
    let _ = Command::new("open").arg(settings).status();
    let _ = Command::new("open").arg("-R").arg(grant).status();
}

pub fn title(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Lines typed at the terminal, read by one thread for the whole setup, so a
/// wait that also listens for `s` never swallows the next answer.
struct Input(Receiver<String>);

impl Input {
    fn start() -> Input {
        let (lines, input) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if lines.send(line.trim().to_string()).is_err() {
                    break;
                }
            }
        });
        Input(input)
    }

    /// Asks `question`; an empty answer (or a closed stdin) is `default`.
    fn yes(&self, question: &str, default: bool) -> bool {
        match self.answer(question).to_lowercase().as_str() {
            "" => default,
            answer => answer.starts_with('y'),
        }
    }

    /// Asks `question`: the line typed, trimmed, as typed; empty for a
    /// closed stdin.
    fn answer(&self, question: &str) -> String {
        eprint!("{question}");
        self.0.recv().unwrap_or_default()
    }

    /// Waits `wait`, or less if `s` is typed: then true.
    #[cfg(target_os = "macos")]
    fn skip_within(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        loop {
            match self
                .0
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(line) if line.eq_ignore_ascii_case("s") => return true,
                Ok(_) => continue,
                Err(RecvTimeoutError::Timeout) => return false,
                // No one types any more: just wait.
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(until.saturating_duration_since(Instant::now()));
                    return false;
                }
            }
        }
    }

    /// Forgets what was typed until now: lines no question has read, and a
    /// line half typed at the terminal.
    fn forget_typed(&self) {
        // SAFETY: tcflush only discards the input the terminal holds for
        // stdin; on a stdin that is no terminal it fails, changing nothing.
        unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) };
        while self.0.try_recv().is_ok() {}
    }
}

/// Ctrl-C stops setup at any step, and the command a step runs with it
/// (the terminal signals both), saying how to pick up again: a step done
/// stays done, so the next setup goes on from there. 130 is a shell's
/// status for a stop by Ctrl-C.
fn stop_on_ctrl_c() {
    extern "C" fn stopped(_: libc::c_int) {
        const STOPPED: &[u8] =
            b"\nSetup stopped. Run `latch setup` again to pick up where you left off.\n";
        // SAFETY: write and _exit are async-signal-safe, and STOPPED is a
        // static buffer of the length given.
        unsafe {
            libc::write(libc::STDERR_FILENO, STOPPED.as_ptr().cast(), STOPPED.len());
            libc::_exit(130);
        }
    }
    let stopped: extern "C" fn(libc::c_int) = stopped;
    // SAFETY: the handler only writes a line and exits, both safe in a
    // signal handler, whichever thread it runs on.
    unsafe { libc::signal(libc::SIGINT, stopped as libc::sighandler_t) };
}

fn say(text: &str) {
    eprintln!("{text}");
}

fn step(what: &str, command: &str) {
    eprintln!("→ {what}: {command}");
}

fn done(text: &str) {
    eprintln!("✓ {text}");
}

/// A step's command failed: its own message, and how to try it again.
fn failed(json: &Value, command: &str) {
    let message = json["error"]["message"].as_str().unwrap_or("it failed");
    eprintln!("✗ {message}\n  Try again later: {command}");
}
