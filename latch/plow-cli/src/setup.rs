//! `plow setup`: at a terminal, from nothing to a Plow agent running on this
//! Mac. It shows the Plow logo, installs what the agent runs on, signs in to
//! Claude Code and, through latch, to Plow, has the person name their agent
//! and pick its number, and starts it in the background. Each step looks
//! first and does only what is missing, so setup can run again at any time:
//! with the same name it keeps that agent, with a new one it adds another. A
//! step that cannot finish stops setup with the one command that fixes it.

use std::io::IsTerminal;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use sha2::{Digest, Sha256};

use crate::background::{self, Tools};
use crate::failure::{BAD_SIGNATURE, FAILED, Failure, NEEDS_SETUP};
use crate::new_agent;
use crate::{logo, output, owner_login, paint, signature};

pub fn run() -> Result<(), Failure> {
    paint::set_color(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    say(&format!("{}\n", logo::lines(&logo::finished()).join("\n")));
    let mut unfinished = Vec::new();
    let brew = || Ok(installs(Command::new("brew").args(["install", "tmux"])));
    tool("tmux", brew)?;
    let claude = tool("claude", install_claude)?;
    // Its own setup and login are left to plow's.
    let latch = LATCH.ensure(&mut unfinished, |latch, tag| {
        latch.args([tag, "--non-interactive"]);
    })?;
    let kitchen = KITCHEN.ensure(&mut unfinished, |_, _| {})?;
    claude_signed_in(&claude)?;
    owner_login::sign_in(&latch)?;
    let home = std::env::home_dir().expect("a home folder");
    let root = home.join("Plow/agents");
    let agent = new_agent::make(
        &latch,
        &root,
        &mut std::io::stdin().lock(),
        &mut std::io::stdout(),
    )?;
    let tools = Tools { kitchen, latch };
    // Claude Code keeps its user config in $CLAUDE_CONFIG_DIR, else in home.
    let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
    let config = config_dir
        .map_or(home.clone(), PathBuf::from)
        .join(".claude.json");
    let real = agent.folder.canonicalize().map_err(|e| {
        Failure::new(FAILED, format!("Can't find {}.", agent.folder.display()))
            .detail("cause", e.to_string())
    })?;
    claude_first_run_done(&config, &real)?;
    let watch = watch(&agent.folder, home.as_path(), &tools.kitchen);
    for line in background::run(&agent.folder, &tools, &watch)? {
        say(&line);
    }
    if !unfinished.is_empty() {
        let message = format!("setup did the rest, but {}", unfinished.join("; "));
        return Err(Failure::new(FAILED, message).next(&again()));
    }
    let name = &agent.name;
    let first = match agent.greeting.as_deref() {
        Some("sent") => format!("Done. {name} is running and just texted you. Check your phone."),
        _ => format!("Done. Text {name} at {} to say hi.", agent.number),
    };
    say(&format!(
        "{first}\n{name} runs in the background. To watch it work:\n   {watch}"
    ));
    Ok(())
}

/// The command that shows the agent in `folder` at work: kitchen's attach.
fn watch(folder: &Path, home: &Path, kitchen: &Path) -> String {
    // A slug needs no quoting; a home might.
    let folder = match folder.strip_prefix(home) {
        Ok(inside) => format!("~/{}", inside.display()),
        Err(_) => quoted(folder),
    };
    // By its path: after the `cd`, a name could find a program in the
    // agent's folder.
    format!("cd {folder} && {} attach", quoted(kitchen))
}

/// Claude Code's first-run questions, answered ahead for the agent's
/// session in `folder`, which no one is there to answer: in `config`, its
/// `.claude.json`, onboarding is done, the text style is Claude Code's
/// default where none was chosen, and the folder (its real path) is
/// trusted. Every other key is kept, and the file is replaced whole, private
/// to this user: it can hold credentials.
fn claude_first_run_done(config: &Path, folder: &Path) -> Result<(), Failure> {
    // A linked config is changed where it is, not replaced by a copy; one
    // linked to nothing is not made anew in the link's place.
    let linked = config.symlink_metadata().is_ok();
    let config = &config.canonicalize().unwrap_or(config.to_path_buf());
    let not_json = || {
        Failure::new(
            FAILED,
            format!(
                "{} is not Claude Code's JSON; fix or move it.",
                config.display()
            ),
        )
    };
    let mut settings = match std::fs::read(config) {
        Ok(text) => {
            serde_json::from_slice(&text).map_err(|e| not_json().detail("cause", e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !linked => serde_json::json!({}),
        Err(e) => {
            let failure = Failure::new(FAILED, format!("Can't read {}.", config.display()));
            return Err(failure.detail("cause", e.to_string()));
        }
    };
    let key = folder.to_string_lossy();
    let object_or_none = |value: &Value| value.is_null() || value.is_object();
    let (projects, project) = (&settings["projects"], &settings["projects"][key.as_ref()]);
    if !settings.is_object() || !object_or_none(projects) || !object_or_none(project) {
        return Err(not_json());
    }
    let before = settings.clone();
    settings["hasCompletedOnboarding"] = true.into();
    if settings["theme"].is_null() {
        settings["theme"] = "dark".into();
    }
    settings["projects"][key.as_ref()]["hasTrustDialogAccepted"] = true.into();
    if settings == before {
        return Ok(());
    }
    crate::write_file(
        config,
        &(serde_json::to_string_pretty(&settings).expect("JSON") + "\n"),
    )
}

/// Whether an installer ran and succeeded. stderr is plow's own error line,
/// so the installer's goes to the transcript on stdout.
fn installs(command: &mut Command) -> bool {
    let status = command.stderr(std::io::stdout()).status();
    status.is_ok_and(|status| status.success())
}

/// Downloads Claude Code's installer into a private folder, then runs it:
/// none of it runs unless all of it arrived.
fn install_claude() -> Result<bool, Failure> {
    let dir = private_folder()?;
    let script = dir.path().join("install.sh");
    let url = "https://claude.ai/install.sh";
    let downloaded = installs(Command::new("curl").args(["-fsSL", url, "-o"]).arg(&script));
    Ok(downloaded && installs(Command::new("bash").arg(&script)))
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

/// Where a program's signed releases are: `latest`, naming the newest, and
/// each release's `SHA256SUMS` and `install.sh` in `folder/<tag>/`, both
/// signatures' trusted comments `<program> <tag>`.
struct Releases {
    program: &'static str,
    latest: &'static str,
    folder: &'static str,
    /// The minisign public key; a debug build takes another from
    /// `PLOW_TEST_RELEASE_KEY`.
    key: &'static str,
    /// What runs its installer and its update for the owner: latch's can
    /// start its host, so they get only a host's environment.
    acting: fn(&Path) -> Command,
}

const LATCH: Releases = Releases {
    program: "latch",
    latest: "https://releases.plow.co/latch-cli/latest.json",
    folder: "https://releases.plow.co/latch-cli/releases",
    key: "RWS5Ni1NXF5p2g7U9HvReN/6scLD8gpzhEZVW//t8Dkn4SyhqAdExFTu",
    acting: crate::background::host,
};

const KITCHEN: Releases = Releases {
    program: "kitchen",
    latest: "https://github.com/plow-pbc/kitchen/releases/latest/download/latest.json",
    folder: "https://github.com/plow-pbc/kitchen/releases/download",
    key: "RWSedcUWMQFtSqUudjZcwrlSNZhdpiJg41KYmGVXvc9oR1B8+ww7f4eF",
    acting: crate::background::for_owner,
};

impl Releases {
    /// The program where it is, updated, else installed by its checked
    /// installer, given its arguments by `arguments` with the release's tag.
    fn ensure(
        &self,
        unfinished: &mut Vec<String>,
        arguments: impl FnOnce(&mut Command, &str),
    ) -> Result<PathBuf, Failure> {
        if let Some(path) = find(self.program) {
            return self.update(path, unfinished);
        }
        let install = || {
            let (dir, tag) = self.installer()?;
            let mut installer = (self.acting)(Path::new("/bin/sh"));
            installer.arg(dir.path().join("install.sh"));
            arguments(&mut installer, &tag);
            Ok(installs(&mut installer))
        };
        tool(self.program, install)
    }

    /// The program at `path`, updated by its own `NAME update`, which
    /// installs only a newer release: setup never installs over one. An
    /// update that fails is added to `unfinished`, and setup goes on with the
    /// one installed.
    fn update(&self, path: PathBuf, unfinished: &mut Vec<String>) -> Result<PathBuf, Failure> {
        let name = self.program;
        let before = version(&path);
        let update = (self.acting)(&path)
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
                unfinished.push(format!("`{name} update` did not work: {why}"));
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
        // latch's `host.running` is false when its update stopped the host:
        // started again at once, with the flags it had, whatever later
        // steps do.
        if answer["host"]["running"] == false {
            say(&format!("{name}: its host stopped for the update"));
            say(&crate::background::latch_host(&path)?);
        }
        Ok(path)
    }

    /// The newest release's tag, and a folder only this user can open holding
    /// its install.sh, once that checks out: `latest` names the release and its
    /// `SHA256SUMS` lists the installer's hash, each signed with the key. The
    /// installer then checks what it downloads in turn.
    fn installer(&self) -> Result<(tempfile::TempDir, String), Failure> {
        let program = self.program;
        let test_key = std::env::var("PLOW_TEST_RELEASE_KEY").ok();
        let key = test_key.filter(|_| cfg!(debug_assertions));
        let key = key.as_deref().unwrap_or(self.key);
        let get = |path: &str| {
            let out = Command::new("curl").args(["-fsSL", path]).output();
            let out = out.ok().filter(|out| out.status.success());
            out.map(|out| out.stdout)
                .ok_or_else(|| Failure::new(FAILED, format!("could not download {path}")))
        };
        let refused = |why: String| {
            Failure::new(
                BAD_SIGNATURE,
                format!(
                    "skipped installing {program} because its installer failed verification ({why})"
                ),
            )
        };
        let signed = |path: &str, bytes: &[u8], tag: &str| {
            let signature = get(&format!("{path}.minisig"))?;
            signature::check(key, program, tag, bytes, &signature)
                .map_err(|why| refused(format!("{path} {why}")))
        };
        let latest = get(self.latest)?;
        let tag = serde_json::from_slice::<Value>(&latest).unwrap_or_default()["tag"]
            .as_str()
            .map(String::from);
        let tag = tag.ok_or_else(|| refused(format!("{} names no release", self.latest)))?;
        signed(self.latest, &latest, &tag)?;
        let sums_path = format!("{}/{tag}/SHA256SUMS", self.folder);
        let sums = get(&sums_path)?;
        signed(&sums_path, &sums, &tag)?;
        let script = get(&format!("{}/{tag}/install.sh", self.folder))?;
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
        saved.map_err(|e| {
            Failure::new(FAILED, format!("could not save {program}'s installer: {e}"))
        })?;
        Ok((dir, tag))
    }
}

/// `name` where it is, else installed by `install`.
fn tool(name: &str, install: impl FnOnce() -> Result<bool, Failure>) -> Result<PathBuf, Failure> {
    if let Some(path) = find(name) {
        say(&format!("{name}: already installed {}", version(&path)));
        return Ok(path);
    }
    if name == "tmux" && find("brew").is_none() {
        let message = "kitchen runs the agent in tmux, which setup installs with Homebrew, and Homebrew is not on PATH";
        let fix = format!(
            "install Homebrew from https://brew.sh (or add it to PATH), then run {}",
            again()
        );
        return Err(Failure::new(NEEDS_SETUP, message.into()).next(&fix));
    }
    say(&format!("Installing {name}…"));
    let installed = install().map_err(|failure| failure.next(&again()))?;
    let path = find(name).filter(|_| installed);
    let failed = || Failure::new(FAILED, format!("{name} did not install")).next(&again());
    let path = path.ok_or_else(failed)?;
    say(&format!("{name}: installed {}", version(&path)));
    Ok(path)
}

/// This setup again, by the path of this plow, which PATH may lack.
fn again() -> String {
    std::env::current_exe().map_or("plow setup".into(), |plow| {
        format!("{} setup", quoted(&plow))
    })
}

/// `name` in a folder on PATH, else in ~/.local/bin, where the installers
/// put it whether or not PATH has it yet; absolute, so it runs from any folder.
fn find(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let local = std::env::home_dir().map(|home| home.join(".local/bin"));
    let mut files = std::env::split_paths(&path)
        .chain(local)
        .map(|dir| dir.join(name));
    files
        .find(|file| file.is_file())
        .and_then(|file| std::path::absolute(file).ok())
}

/// What `PROGRAM --version` says, as `kitchen 0.1.0 (28)` or the version in
/// latch's `{"version": …}`; empty if it says nothing (tmux).
fn version(program: &Path) -> String {
    let out = crate::background::for_owner(program)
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
        // A plow plugin installed for every folder must not receive the agent's chats here.
        .env("PLOW_RECEIVE", "off")
        .stdin(Stdio::null())
        .output();
    if !answered.is_ok_and(|out| out.status.success()) {
        // A key in the environment wins over the login; a new login cannot fix it.
        let keys = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];
        let key = keys.into_iter().find(|key| std::env::var_os(key).is_some());
        let fix = key.map_or(login, |key| format!("unset {key}, then run {}", again()));
        let message = "Claude Code is signed in but could not answer a request";
        return Err(Failure::new(NEEDS_SETUP, message.into()).next(&fix));
    }
    say("Claude Code: signed in");
    Ok(())
}

/// `path` as one POSIX shell word.
pub(crate) fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

fn say(text: &str) {
    output::print_text(&format!("{}\n", text.trim_end()));
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;

    #[test]
    fn claudes_first_run_is_answered_and_the_rest_of_its_config_kept() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        let before = json!({
            "oauthAccount": {"emailAddress": "a@b.c"},
            "theme": "light",
            "projects": {"/a": {"hasTrustDialogAccepted": false, "allowedTools": ["x"]}},
        });
        std::fs::write(&config, before.to_string()).unwrap();
        claude_first_run_done(&config, Path::new("/a")).unwrap();
        // A linked config stays linked; what it leads to changes.
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&config, &link).unwrap();
        claude_first_run_done(&link, Path::new("/b c")).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        let after: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert_eq!(
            after,
            json!({
                "oauthAccount": {"emailAddress": "a@b.c"},
                "theme": "light",
                "hasCompletedOnboarding": true,
                "projects": {
                    "/a": {"hasTrustDialogAccepted": true, "allowedTools": ["x"]},
                    "/b c": {"hasTrustDialogAccepted": true},
                },
            })
        );
        let mode = std::fs::metadata(&config).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        // With no config yet, and no text style chosen, Claude Code's default.
        let config = dir.path().join("new/.claude.json");
        claude_first_run_done(&config, Path::new("/a")).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert_eq!(after["theme"], "dark");
    }

    #[test]
    fn a_claude_config_that_is_not_its_json_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        for text in [
            "{oops",
            "[]",
            r#"{"projects": []}"#,
            r#"{"projects": {"/a": []}}"#,
        ] {
            std::fs::write(&config, text).unwrap();
            let failed = claude_first_run_done(&config, Path::new("/a")).unwrap_err();
            assert!(
                failed.message.contains("fix or move it"),
                "{}",
                failed.message
            );
            assert_eq!(std::fs::read_to_string(&config).unwrap(), text);
        }
        // Nor is a link to nothing replaced.
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(dir.path().join("gone.json"), &link).unwrap();
        assert!(claude_first_run_done(&link, Path::new("/a")).is_err());
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    }
}
