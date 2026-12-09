//! `plow setup`: at a terminal, from nothing to a Plow agent running on this
//! Mac. It shows the Plow logo, installs what the agent runs on, then runs
//! its steps in order. Each step looks first and does only what is missing,
//! so setup can run again at any time. A step that cannot finish stops
//! setup with the one command that fixes it.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::failure::{FAILED, Failure, NEEDS_SETUP};
use crate::{logo, output, paint};

/// What setup has in hand for its steps: the programs the agent runs on,
/// where setup found or installed them. Not every step runs every one.
#[allow(dead_code)]
pub struct Setup {
    pub plow: PathBuf,
    pub tmux: PathBuf,
    pub claude: PathBuf,
    pub latch: PathBuf,
    pub kitchen: PathBuf,
}

type Step = fn(&mut Setup) -> Result<(), Failure>;

/// Setup's steps after the installs, in order; the first failure stops it.
const STEPS: &[Step] = &[claude_signed_in];

pub fn run() -> Result<(), Failure> {
    paint::set_color(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    say(&format!("{}\n", logo::lines(&logo::finished()).join("\n")));
    let mut setup = Setup {
        plow: std::env::current_exe().map_err(|e| Failure::new(FAILED, e.to_string()))?,
        tmux: tool("tmux", "brew install tmux", false)?,
        claude: tool(
            "claude",
            "curl -fsSL https://claude.ai/install.sh | bash",
            false,
        )?,
        latch: tool("latch", LATCH, true)?,
        kitchen: tool("kitchen", KITCHEN, true)?,
    };
    for step in STEPS {
        step(&mut setup)?;
    }
    say("Done. Run plow setup again any time.");
    Ok(())
}

/// latch's installer, leaving its own setup and login to plow's steps.
const LATCH: &str =
    "curl -fsSL https://releases.plow.co/latch-cli/install.sh | sh -s -- --non-interactive";
const KITCHEN: &str =
    "curl -fsSL https://github.com/plow-pbc/kitchen/releases/latest/download/install.sh | sh";

/// `name` where it is, else installed by the shell command `install`. With
/// `update`, one already there is updated by its own `NAME update`, which
/// installs only a newer release: setup never installs over one.
fn tool(name: &str, install: &str, update: bool) -> Result<PathBuf, Failure> {
    if let Some(path) = find(name) {
        let before = version(&path);
        let updated = update && succeeds(Command::new(&path).arg("update"));
        say(&match (update, updated, version(&path)) {
            (false, _, _) => format!("{name}: already installed {before}"),
            (true, false, _) => format!("{name}: {before}; `{name} update` did not work"),
            (true, true, after) if after == before => format!("{name}: {before}, the newest"),
            (true, true, after) => format!("{name}: updated from {before} to {after}"),
        });
        return Ok(path);
    }
    if name == "tmux" && find("brew").is_none() {
        let message = "kitchen runs the agent in tmux, which setup installs with Homebrew";
        let fix = "install Homebrew from https://brew.sh, then run plow setup again";
        return Err(Failure::new(NEEDS_SETUP, message.into()).next(fix));
    }
    say(&format!("Installing {name}…"));
    let ran = Command::new("/bin/sh").args(["-c", install]).status();
    let path = find(name).filter(|_| ran.is_ok_and(|status| status.success()));
    let path =
        path.ok_or_else(|| Failure::new(FAILED, format!("{name} did not install")).next(install))?;
    say(&format!("{name}: installed {}", version(&path)));
    Ok(path)
}

/// Whether `command` exits 0; what it prints is not shown.
fn succeeds(command: &mut Command) -> bool {
    let out = command.stdin(Stdio::null()).output();
    out.is_ok_and(|out| out.status.success())
}

/// `name` in a folder on PATH, else in ~/.local/bin, where the installers
/// put it whether or not PATH has it yet.
fn find(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let local = std::env::home_dir().map(|home| home.join(".local/bin"));
    let mut dirs = std::env::split_paths(&path).chain(local);
    dirs.find_map(|dir| Some(dir.join(name)).filter(|file| file.is_file()))
}

/// What `PROGRAM --version` says, as `kitchen 0.1.0 (28)` or the version in
/// latch's `{"version": …}`; empty if it says nothing (tmux).
fn version(program: &Path) -> String {
    let out = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = out.map_or(String::new(), |out| {
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    });
    let json: Option<serde_json::Value> = serde_json::from_str(&text).ok();
    json.and_then(|json| json["version"].as_str().map(String::from))
        .unwrap_or(text)
}

/// Claude Code signed in, through its own sign-in in the browser if it was not.
fn claude_signed_in(setup: &mut Setup) -> Result<(), Failure> {
    let signed_in = || succeeds(Command::new(&setup.claude).args(["auth", "status"]));
    if !signed_in() {
        say("Claude Code: signing in, in your browser…");
        let _ = Command::new(&setup.claude).args(["auth", "login"]).status();
        if !signed_in() {
            let message = "Claude Code is not signed in, and kitchen needs it to start the agent";
            return Err(Failure::new(NEEDS_SETUP, message.into()).next("claude auth login"));
        }
    }
    say("Claude Code: signed in");
    Ok(())
}

fn say(text: &str) {
    output::print_text(&format!("{}\n", text.trim_end()));
}
