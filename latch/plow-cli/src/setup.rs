//! `plow setup`: at a terminal, from nothing to a Plow agent running on this
//! Mac. It shows the Plow logo, installs what the agent runs on, and signs
//! in to Claude Code. Each step looks first and does only what is missing,
//! so setup can run again at any time. A step that cannot finish stops
//! setup with the one command that fixes it.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::failure::{FAILED, Failure, NEEDS_SETUP};
use crate::{logo, output, paint};

pub fn run() -> Result<(), Failure> {
    paint::set_color(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    say(&format!("{}\n", logo::lines(&logo::finished()).join("\n")));
    tool("tmux", "brew install tmux", false)?;
    let claude = tool(
        "claude",
        &fetched("https://claude.ai/install.sh", "bash \"$f\""),
        false,
    )?;
    let latch = "https://releases.plow.co/latch-cli/install.sh";
    // Its own setup and login are left to plow's.
    tool(
        "latch",
        &fetched(latch, "sh \"$f\" --non-interactive"),
        true,
    )?;
    let kitchen = "https://github.com/plow-pbc/kitchen/releases/latest/download/install.sh";
    tool("kitchen", &fetched(kitchen, "sh \"$f\""), true)?;
    claude_signed_in(&claude)?;
    say("Done. Run plow setup again any time.");
    Ok(())
}

/// A shell command that downloads the installer at `url` to `$f`, then
/// runs `run`: none of the installer runs unless all of it arrived.
fn fetched(url: &str, run: &str) -> String {
    format!("f=$(mktemp) && trap 'rm -f \"$f\"' EXIT && curl -fsSL {url} -o \"$f\" && {run}")
}

/// `name` where it is, else installed by the shell command `install`. With
/// `update`, one already there is updated by its own `NAME update`, which
/// installs only a newer release: setup never installs over one.
fn tool(name: &str, install: &str, update: bool) -> Result<PathBuf, Failure> {
    if let Some(path) = find(name) {
        let before = version(&path);
        if !update {
            say(&format!("{name}: already installed {before}"));
            return Ok(path);
        }
        // Each updater answers one JSON object: `updated`, and latch's
        // `host.next` when the update stopped a host that ran in a terminal;
        // or, failing, its error.
        let out = Command::new(&path)
            .arg("update")
            .stdin(Stdio::null())
            .output();
        let out = out.map_err(|e| Failure::new(FAILED, format!("{name} update: {e}")))?;
        let json = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).unwrap_or_default();
        let (answer, error) = (json(&out.stdout), json(&out.stderr));
        say(&match (out.status.success(), &answer["updated"]) {
            (false, _) => {
                let printed = String::from_utf8_lossy(&out.stderr);
                let why = error["error"]["message"].as_str().unwrap_or(printed.trim());
                format!(
                    "{name}: {}; `{name} update` did not work: {why}",
                    version(&path)
                )
            }
            // latch reinstalls its own build when helpers it runs are missing.
            (true, Value::Bool(true)) => match version(&path) {
                after if after == before => format!("{name}: {before}, repaired"),
                after => format!("{name}: updated from {before} to {after}"),
            },
            (true, _) => format!("{name}: {before}, the newest"),
        });
        if let Some(next) = answer["host"]["next"].as_str() {
            let program = next.strip_prefix(name).unwrap_or(next);
            let next = format!("{}{program}", quoted(&path));
            say(&format!(
                "{name}: its host stopped for the update; start it again with {next}"
            ));
        }
        return Ok(path);
    }
    if name == "tmux" && find("brew").is_none() {
        let message = "kitchen runs the agent in tmux, which setup installs with Homebrew, and Homebrew is not on PATH";
        let fix =
            "install Homebrew from https://brew.sh (or add it to PATH), then run plow setup again";
        return Err(Failure::new(NEEDS_SETUP, message.into()).next(fix));
    }
    say(&format!("Installing {name}…"));
    // stderr is plow's own error line; the installer's goes to the transcript.
    let ran = Command::new("/bin/sh")
        .args(["-c", install])
        .stderr(std::io::stdout())
        .status();
    let path = find(name).filter(|_| ran.is_ok_and(|status| status.success()));
    let path =
        path.ok_or_else(|| Failure::new(FAILED, format!("{name} did not install")).next(install))?;
    say(&format!("{name}: installed {}", version(&path)));
    Ok(path)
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
fn claude_signed_in(claude: &Path) -> Result<(), Failure> {
    let signed_in = || {
        let status = Command::new(claude)
            .args(["auth", "status"])
            .stdin(Stdio::null())
            .output();
        status.is_ok_and(|out| out.status.success())
    };
    if !signed_in() {
        say("Claude Code: signing in, in your browser…");
        let _ = Command::new(claude).args(["auth", "login"]).status();
        if !signed_in() {
            let message = "Claude Code is not signed in, and kitchen needs it to start the agent";
            let fix = format!("{} auth login", quoted(claude));
            return Err(Failure::new(NEEDS_SETUP, message.into()).next(&fix));
        }
    }
    say("Claude Code: signed in");
    Ok(())
}

/// `path` as one POSIX shell word.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

fn say(text: &str) {
    output::print_text(&format!("{}\n", text.trim_end()));
}
