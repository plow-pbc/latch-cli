//! `plow setup`: at a terminal, from nothing to a Plow agent running on this
//! Mac. It shows the Plow logo, installs what the agent runs on, and signs
//! in to Claude Code. Each step looks first and does only what is missing,
//! so setup can run again at any time. A step that cannot finish stops
//! setup with the one command that fixes it.

use std::io::IsTerminal;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use sha2::{Digest, Sha256};

use crate::failure::{BAD_SIGNATURE, FAILED, Failure, NEEDS_SETUP};
use crate::{logo, output, paint, signature};

pub fn run() -> Result<(), Failure> {
    paint::set_color(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    say(&format!("{}\n", logo::lines(&logo::finished()).join("\n")));
    tool(
        "tmux",
        || Ok(installs(Command::new("brew").args(["install", "tmux"]))),
        false,
    )?;
    let claude = tool(
        "claude",
        || fetched("https://claude.ai/install.sh", "bash"),
        false,
    )?;
    // Its own setup and login are left to plow's.
    let latch = || {
        let (dir, tag) = latch_installer()?;
        let script = dir.path().join("install.sh");
        Ok(installs(
            Command::new("/bin/sh")
                .arg(script)
                .args([&tag, "--non-interactive"]),
        ))
    };
    tool("latch", latch, true)?;
    let kitchen = "https://github.com/plow-pbc/kitchen/releases/latest/download/install.sh";
    tool("kitchen", || fetched(kitchen, "/bin/sh"), true)?;
    claude_signed_in(&claude)?;
    say("Done. Run plow setup again any time.");
    Ok(())
}

/// Whether an installer ran and succeeded. stderr is plow's own error line,
/// so the installer's goes to the transcript on stdout.
fn installs(command: &mut Command) -> bool {
    let status = command.stderr(std::io::stdout()).status();
    status.is_ok_and(|status| status.success())
}

/// Downloads the installer at `url` into a private folder, then runs it
/// with `shell`: none of it runs unless all of it arrived.
fn fetched(url: &str, shell: &str) -> Result<bool, Failure> {
    let dir = private_folder()?;
    let script = dir.path().join("install.sh");
    let downloaded = installs(Command::new("curl").args(["-fsSL", url, "-o"]).arg(&script));
    Ok(downloaded && installs(Command::new(shell).arg(&script)))
}

/// A new folder only this user can open, so no one else can change an
/// installer in it; it goes when the value does.
fn private_folder() -> Result<tempfile::TempDir, Failure> {
    let dir = tempfile::Builder::new()
        .prefix("plow-setup-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir();
    dir.map_err(|e| {
        Failure::new(
            FAILED,
            format!("could not make a folder for an installer: {e}"),
        )
    })
}

/// latch's releases, and the minisign key (id DA695E5C4D2D36B9) they are
/// signed with; a debug build takes another from `PLOW_TEST_RELEASE_KEY`.
const LATCH_RELEASES: &str = "https://releases.plow.co/latch-cli";
const RELEASE_KEY: &str = "RWS5Ni1NXF5p2g7U9HvReN/6scLD8gpzhEZVW//t8Dkn4SyhqAdExFTu";

/// The newest latch release's tag, and a folder only this user can open
/// holding its install.sh, once that checks
/// out: `latest.json` names the release and `SHA256SUMS` lists the
/// installer's hash, each signed with the release key as `latch <tag>`. The
/// installer then checks everything it downloads in turn.
fn latch_installer() -> Result<(tempfile::TempDir, String), Failure> {
    let test_key = std::env::var("PLOW_TEST_RELEASE_KEY").ok();
    let key = test_key.filter(|_| cfg!(debug_assertions));
    let key = key.as_deref().unwrap_or(RELEASE_KEY);
    let get = |path: &str| {
        let out = Command::new("curl")
            .args(["-fsSL", &format!("{LATCH_RELEASES}/{path}")])
            .output();
        let out = out.ok().filter(|out| out.status.success());
        out.map(|out| out.stdout)
            .ok_or_else(|| Failure::new(FAILED, format!("could not download latch's {path}")))
    };
    let refused = |why: String| {
        Failure::new(
            BAD_SIGNATURE,
            format!("skipped installing latch because its installer failed verification ({why})"),
        )
    };
    let signed = |path: &str, bytes: &[u8], tag: &str| {
        let signature = get(&format!("{path}.minisig"))?;
        signature::check(key, "latch", tag, bytes, &signature)
            .map_err(|why| refused(format!("{path} {why}")))
    };
    let latest = get("latest.json")?;
    let tag = serde_json::from_slice::<Value>(&latest).unwrap_or_default()["tag"]
        .as_str()
        .map(String::from);
    let tag = tag.ok_or_else(|| refused("latest.json names no release".into()))?;
    signed("latest.json", &latest, &tag)?;
    let sums_path = format!("releases/{tag}/SHA256SUMS");
    let sums = get(&sums_path)?;
    signed(&sums_path, &sums, &tag)?;
    let script = get(&format!("releases/{tag}/install.sh"))?;
    let hash: String = Sha256::digest(&script)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !String::from_utf8_lossy(&sums)
        .lines()
        .any(|line| line == format!("{hash}  install.sh"))
    {
        return Err(refused(format!(
            "its install.sh is not the one {tag}'s SHA256SUMS lists"
        )));
    }
    let dir = private_folder()?;
    let saved = std::fs::write(dir.path().join("install.sh"), script);
    saved.map_err(|e| Failure::new(FAILED, format!("could not save latch's installer: {e}")))?;
    Ok((dir, tag))
}

/// `name` where it is, else installed by `install`. With
/// `update`, one already there is updated by its own `NAME update`, which
/// installs only a newer release: setup never installs over one.
fn tool(
    name: &str,
    install: impl FnOnce() -> Result<bool, Failure>,
    update: bool,
) -> Result<PathBuf, Failure> {
    if let Some(path) = find(name) {
        let before = version(&path);
        if !update {
            say(&format!("{name}: already installed {before}"));
            return Ok(path);
        }
        let update = Command::new(&path)
            .arg("update")
            .stdin(Stdio::null())
            .output();
        // An update can move what the old path led to.
        let path = find(name).unwrap_or(path);
        // Each updater answers one JSON object: `updated`, and latch's
        // `host.next` when the update stopped a host that ran in a terminal;
        // or, failing, its error.
        let out = update.map_err(|e| Failure::new(FAILED, format!("{name} update: {e}")))?;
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
            (true, _) => format!("{name}: {before}, unchanged"),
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
    let installed = install()?;
    let path = find(name).filter(|_| installed);
    let plow = std::env::current_exe().map_or("plow".into(), |plow| quoted(&plow));
    let failed =
        || Failure::new(FAILED, format!("{name} did not install")).next(&format!("{plow} setup"));
    let path = path.ok_or_else(failed)?;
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

/// Claude Code signed in, through its own sign-in in the browser if it was
/// not. `auth status` can accept a login Claude cannot use, so a one-line
/// request, from an empty folder so no project's settings or hooks load,
/// proves it; what Claude says is not shown.
fn claude_signed_in(claude: &Path) -> Result<(), Failure> {
    let status = || {
        let out = Command::new(claude)
            .args(["auth", "status"])
            .stdin(Stdio::null())
            .output();
        out.is_ok_and(|out| out.status.success())
    };
    let login = format!("{} auth login", quoted(claude));
    if !status() {
        say("Claude Code: signing in, in your browser…");
        let _ = Command::new(claude)
            .args(["auth", "login"])
            .stderr(std::io::stdout())
            .status();
        if !status() {
            let message = "Claude Code is not signed in, and kitchen needs it to start the agent";
            return Err(Failure::new(NEEDS_SETUP, message.into()).next(&login));
        }
    }
    let empty = private_folder()?;
    let answered = Command::new(claude)
        .args(["-p", "Reply with OK."])
        .current_dir(empty.path())
        .stdin(Stdio::null())
        .output();
    if !answered.is_ok_and(|out| out.status.success()) {
        // A key in the environment wins over the login; a new login cannot fix it.
        let keys = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];
        let key = keys.into_iter().find(|key| std::env::var_os(key).is_some());
        let fix = key.map_or(login, |key| {
            format!("unset {key}, then run plow setup again")
        });
        let message = "Claude Code is signed in but could not answer a request";
        return Err(Failure::new(NEEDS_SETUP, message.into()).next(&fix));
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
