//! `plow setup`: at a terminal, from nothing to a Plow agent running on this
//! Mac. It shows the Plow logo, installs what the agent runs on, signs in to
//! Claude Code and, through latch, to Plow, has the person pick their agent's
//! number and name it, and once they press Enter makes it, starts it in
//! the background and opens it in their terminal. Each step looks first and
//! does only what is missing, so setup can run again at any time: with the
//! same name it keeps that agent, with a new one it adds another. A step that
//! cannot finish stops setup with one line, the log that holds the rest, and
//! the command that fixes it.

use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use serde_json::Value;

use sha2::{Digest, Sha256};

use crate::background::{self, Tools};
use crate::cli::SetupArgs;
use crate::failure::{BAD_SIGNATURE, FAILED, Failure, NEEDS_SETUP};
use crate::new_agent::{self, Agent, Folders};
use crate::progress::{self, dim, done, say};
use crate::{logo, owner_login, paint, signature};

/// What the agent runs on, in the order setup installs it: the program,
/// its name for people, and why the agent needs it. kitchen runs the agent
/// in tmux, which comes with it.
const TOOLS: [(&str, &str, &str); 3] = [
    ("claude", "Claude Code", "the AI your agent thinks with"),
    (
        "latch",
        "computer use (latch)",
        "lets your agent use this Mac, and connects it to Plow and your texts",
    ),
    ("kitchen", HARNESS, "starts your agent and keeps it going"),
];

/// kitchen's name for people.
const HARNESS: &str = "agent harness (kitchen)";

/// `program`'s name for people.
fn label(program: &str) -> &str {
    let tool = TOOLS.iter().find(|(name, ..)| *name == program);
    tool.map_or(program, |(_, label, _)| label)
}

/// Setup, failing at a terminal with a line a person reads; the whole
/// error goes to the log, and to stderr for a program.
pub fn main(asked: &SetupArgs) -> ExitCode {
    let Err(failure) = run(asked) else {
        return ExitCode::SUCCESS;
    };
    progress::log(&failure.to_json());
    if !std::io::stderr().is_terminal() {
        return failure.report();
    }
    progress::failed(&failure, &again());
    ExitCode::from(failure.code.exit)
}

fn run(asked: &SetupArgs) -> Result<(), Failure> {
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    paint::set_color(color);
    let home = std::env::home_dir().expect("a home folder");
    progress::open_log(&home)?;
    let whole = |dir: &PathBuf| {
        std::path::absolute(dir)
            .map_err(|e| Failure::new(FAILED, format!("{}: {e}", dir.display())))
    };
    if let Some(dir) = &asked.latch_state_dir {
        let _ = background::LATCH_STATE.set(whole(dir)?);
    }
    say(&format!("{}\n", logo::lines(&logo::finished()).join("\n")));
    let title = paint::strong("Plow setup");
    say(&format!(
        "  {title}  {}\n",
        dim("· a texting agent on this Mac")
    ));
    let [claude, latch, kitchen] = progress::spin("Checking your system…", || {
        TOOLS.map(|(name, ..)| find(name))
    });
    let tmux = find("tmux");
    let brew = find("brew").is_some();
    done(match brew {
        true => "Homebrew found",
        false => "Checked your system",
    });
    if tmux.is_none() && !brew {
        let message = format!(
            "the {HARNESS} runs your agent in tmux, which setup installs with Homebrew, and Homebrew is not on PATH"
        );
        let fix = format!(
            "install Homebrew from https://brew.sh (or add it to PATH), then run {}",
            again()
        );
        return Err(Failure::new(NEEDS_SETUP, message).next(&fix));
    }
    // Without tmux, the agent harness is not all there.
    let versions = progress::spin("Checking configuration…", || {
        [
            claude.as_ref(),
            latch.as_ref(),
            tmux.as_ref().and(kitchen.as_ref()),
        ]
        .map(|path| path.map(|path| version(path)))
    });
    done(&match versions.iter().flatten().count() {
        0 => "Nothing set up yet".into(),
        n => format!("{n} of {} tools already here", TOOLS.len()),
    });
    let mut missing = Vec::new();
    for ((name, label, why), version) in TOOLS.iter().zip(&versions) {
        match version {
            Some(version) => done(&format!(
                "{} · already installed",
                shown(name, label, version)
            )),
            None => missing.push(wanted(label, why)),
        }
    }
    if !missing.is_empty() {
        say(&format!(
            "\n  To run your agent, Plow needs to install:\n\n{}\n",
            missing.join("\n")
        ));
        if !asked.yes {
            print!("  Install them now? [Y/n] ");
            std::io::stdout().flush().ok();
            // Enter itself, y or yes: not spaces with no Enter after them.
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            let yes = ["y", "yes"].contains(&answer.trim().to_lowercase().as_str());
            if !yes && !matches!(answer.as_str(), "\n" | "\r\n") {
                return Err(Failure::new(FAILED, "Nothing was installed.".into()).next(&again()));
            }
            say("");
        }
    }
    let mut unfinished = Vec::new();
    let claude = match claude {
        Some(claude) => claude,
        None => install("claude", install_claude)?,
    };
    // Its own setup and login are left to plow's.
    let as_is = asked.tools_as_is;
    let latch = LATCH.ensure(latch, as_is, &mut unfinished, |latch, tag| {
        latch.args([tag, "--non-interactive"]);
        Ok(())
    })?;
    let add_tmux = || match &tmux {
        Some(_) => Ok(()),
        None => install_tmux(),
    };
    if kitchen.is_some() && tmux.is_none() {
        install("kitchen", || add_tmux().map(|()| true))?;
    }
    let kitchen = KITCHEN.ensure(kitchen, as_is, &mut unfinished, |_, _| add_tmux())?;
    progress::heading("Claude");
    claude_signed_in(&claude)?;
    let mut folders = Folders::of(&home);
    if let Some(dir) = &asked.credentials_dir {
        folders.store = whole(dir)?;
    }
    let created = &mut |folder: &Path| claude_first_run_done(Some(folder));
    let (input, out) = (&mut std::io::stdin().lock(), &mut std::io::stdout());
    let (folder, name, number) = if asked.no_line {
        progress::heading("Your team");
        let (folder, name) = new_agent::team(&latch, &folders, asked, input, out, created)?;
        (folder, name, None)
    } else {
        progress::heading("Plow");
        // Its questions go where its code to text does: stderr, at a terminal.
        owner_login::sign_in(&latch, input, &mut std::io::stderr())?;
        progress::heading("Your agent");
        let ready = &mut |agent: &Agent, made: bool, input: &mut dyn BufRead| {
            handoff(agent, made, &home, &kitchen, input, asked.yes)
        };
        let agent = new_agent::make(&latch, &folders, asked, input, out, created, ready)?;
        (agent.folder, agent.name, Some(agent.number))
    };
    let tools = Tools { kitchen, latch };
    claude_first_run_done(None)?;
    let started = progress::spin(&format!("Starting {name} in the background…"), || {
        // The host needs the Plow sign-in, skipped without a line.
        let agent = number.is_some();
        background::run(&folder, &tools, agent, agent && !as_is)
    })?;
    progress::log(&started.join("\n"));
    let back = come_back(&folder, &home, &tools.kitchen);
    say(&format!("  Opening {name}…"));
    // Until the person leaves it.
    let mut attach = background::kitchen(&tools.kitchen);
    attach.arg("attach").current_dir(&folder);
    // A program reading setup's stderr gets only its error line.
    if !std::io::stderr().is_terminal() {
        attach.stderr(progress::to_log());
    }
    let attached = attach.status();
    if !attached.is_ok_and(|status| status.success()) {
        let message = format!("{name} is running, but setup couldn't open it here");
        return Err(Failure::new(FAILED, message).next(&back));
    }
    // Only now: a sous left on Claude's first-run screens needed the attach.
    if !unfinished.is_empty() {
        let message = format!(
            "setup did the rest, but {} didn't work",
            unfinished.join(" and ")
        );
        return Err(Failure::new(FAILED, message).next(&again()));
    }
    say("");
    done(&format!(
        "{name}'s kitchen is still running in the background."
    ));
    if let Some(number) = number {
        say(&format!("  Text {name} at {number} anytime."));
    }
    say(&format!("  To drop back in: {back}"));
    Ok(())
}

/// What happens once the person presses Enter, and how to leave and come
/// back; then Enter, unless they said `yes` ahead. `made` says whether the
/// agent is new.
fn handoff(
    agent: &Agent,
    made: bool,
    home: &Path,
    kitchen: &Path,
    input: &mut dyn BufRead,
    yes: bool,
) -> Result<(), Failure> {
    let (name, number) = (&agent.name, &agent.number);
    let back = come_back(&agent.folder, home, kitchen);
    let first = match made {
        true => format!("• {name} gets {number} and sends you a quick hello."),
        false => format!("• {name} is already set up on {number}."),
    };
    let lines = [
        format!("You're almost set. Next, we'll launch {name}'s kitchen:"),
        String::new(),
        first,
        format!("• {name}'s kitchen opens right here in this window."),
        "• If Claude asks a question or two, just answer to finish up.".into(),
        String::new(),
        format!("Feel free to close this window anytime — {name} stays running."),
        format!("To drop back in: {back}"),
        String::new(),
        "(Or press Ctrl-b then d to step out and keep this window.)".into(),
    ];
    let width = lines
        .iter()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    say(&format!(
        "\n  {}",
        dim(&format!("╭{}╮", "─".repeat(width + 2)))
    ));
    for (i, line) in lines.iter().enumerate() {
        let padded = format!("{line:<width$}");
        let padded = match line.starts_with('(') {
            _ if i == 0 => paint::bold(&padded, paint::VOLT),
            true => dim(&padded),
            false => padded,
        };
        say(&format!("  {} {padded} {}", dim("│"), dim("│")));
    }
    say(&format!(
        "  {}\n",
        dim(&format!("╰{}╯", "─".repeat(width + 2)))
    ));
    if yes {
        return Ok(());
    }
    print!("  Press Enter to launch {name}'s kitchen ");
    std::io::stdout().flush().ok();
    // Only Enter itself: not a word, nor spaces with no Enter after them.
    let mut answer = String::new();
    let _ = input.read_line(&mut answer);
    if !matches!(answer.as_str(), "\n" | "\r\n") {
        let message = format!("setup stopped before opening {name}: it goes on only with Enter");
        return Err(Failure::new(FAILED, message).next(&again()));
    }
    say("");
    Ok(())
}

/// How to open the agent again: kitchen by its path, which PATH may lack,
/// and which after the `cd` a name could find in the agent's folder.
fn come_back(folder: &Path, home: &Path, kitchen: &Path) -> String {
    let folder = tilde(folder, home);
    format!("cd {folder} && {} attach", tilde(kitchen, home))
}

/// `path` as a shell word, from `~` when what follows needs no quoting.
fn tilde(path: &Path, home: &Path) -> String {
    let inside = path.strip_prefix(home).ok().and_then(Path::to_str);
    match inside.filter(|inside| inside.is_empty() || plain(inside)) {
        Some(inside) => format!("~/{inside}"),
        None => quoted(path),
    }
}

/// Whether a shell takes `word` as it is.
fn plain(word: &str) -> bool {
    let mut chars = word.chars();
    !word.is_empty() && chars.all(|c| c.is_alphanumeric() || "._/-".contains(c))
}

/// tmux, which kitchen runs the agent in, installed with Homebrew.
fn install_tmux() -> Result<(), Failure> {
    if run_logged(Command::new("brew").args(["install", "tmux"])) && find("tmux").is_some() {
        return Ok(());
    }
    let message = format!("Setup couldn't make tmux available for the {HARNESS} using Homebrew.");
    Err(Failure::new(FAILED, message))
}

/// A line of the list of what setup installs: the tool and why.
fn wanted(label: &str, why: &str) -> String {
    format!("    • {}: {}", paint::strong(label), dim(why))
}

/// A tool and its version: the first word `--version` says after its name.
fn shown(name: &str, label: &str, version: &str) -> String {
    let version = version.strip_prefix(name).unwrap_or(version);
    match version.split_whitespace().next() {
        None => label.into(),
        Some(version) => format!("{label} {}", dim(version)),
    }
}

/// Whether a program ran and succeeded; all it prints goes to the log,
/// and it gets no input, so a question can't stop setup unseen.
fn run_logged(command: &mut Command) -> bool {
    let command = command.stdin(Stdio::null()).stdout(progress::to_log());
    let status = command.stderr(progress::to_log()).status();
    status.is_ok_and(|status| status.success())
}

/// Downloads Claude Code's installer into a private folder, then runs it:
/// none of it runs unless all of it arrived.
fn install_claude() -> Result<bool, Failure> {
    let dir = private_folder()?;
    let script = dir.path().join("install.sh");
    let url = "https://claude.ai/install.sh";
    // Not logged: curl's errors can name a proxy with its password.
    let downloaded = Command::new("curl")
        .args(["-fsSL", url, "-o"])
        .arg(&script)
        .stdin(Stdio::null())
        .output();
    let downloaded = downloaded.is_ok_and(|out| out.status.success());
    Ok(downloaded && run_logged(Command::new("bash").arg(&script)))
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
    /// The program where it is, updated unless `as_is`, else installed by its checked
    /// installer, given its arguments by `arguments` with the release's tag,
    /// which can stop the install.
    fn ensure(
        &self,
        found: Option<PathBuf>,
        as_is: bool,
        unfinished: &mut Vec<String>,
        arguments: impl FnOnce(&mut Command, &str) -> Result<(), Failure>,
    ) -> Result<PathBuf, Failure> {
        if let Some(path) = found {
            return match as_is {
                true => Ok(path),
                false => self.update(path, unfinished),
            };
        }
        let installer = || {
            let (dir, tag) = self.installer()?;
            let mut installer = (self.acting)(Path::new("/bin/sh"));
            installer.arg(dir.path().join("install.sh"));
            arguments(&mut installer, &tag)?;
            Ok(run_logged(&mut installer))
        };
        install(self.program, installer)
    }

    /// The program at `path`, updated by its own `NAME update`, which
    /// installs only a newer release: setup never installs over one. An
    /// update that fails is added to `unfinished`, and setup goes on with the
    /// one installed.
    fn update(&self, path: PathBuf, unfinished: &mut Vec<String>) -> Result<PathBuf, Failure> {
        let name = self.program;
        let before = version(&path);
        let update = progress::spin(&format!("Checking {} for updates…", label(name)), || {
            (self.acting)(&path)
                .arg("update")
                .stdin(Stdio::null())
                .output()
        });
        // An update can move what the old path led to.
        let path = find(name).unwrap_or(path);
        // Each updater answers one JSON object: `updated`, and latch's
        // `host.next` when the update stopped a host that ran in a terminal;
        // or, failing, its error.
        let out = update.map_err(|e| Failure::new(FAILED, format!("{name} update: {e}")))?;
        let json = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).unwrap_or_default();
        let answer = json(&out.stdout);
        progress::log(&format!(
            "{name} update: {}",
            String::from_utf8_lossy(&out.stdout)
        ));
        progress::log(&String::from_utf8_lossy(&out.stderr));
        match (out.status.success(), &answer["updated"]) {
            (false, _) => {
                unfinished.push(format!("`{name} update`"));
                progress::warn(&format!(
                    "{} couldn't update; setup goes on with this one",
                    label(name)
                ));
            }
            // latch reinstalls its own build when helpers it runs are missing.
            (true, Value::Bool(true)) => match version(&path) {
                after if after == before => {
                    done(&format!("{} · repaired", shown(name, label(name), &before)))
                }
                after => done(&format!("{} updated from {before} to {after}", label(name))),
            },
            (true, _) => {}
        }
        // latch's `host.running` is false when its update stopped the host:
        // started again at once, with the flags it had, whatever later
        // steps do.
        if answer["host"]["running"] == false {
            progress::log(&format!("{name}: its host stopped for the update"));
            progress::log(&crate::background::latch_host(&path)?);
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

/// `name` installed by `install`, behind a spinner.
fn install(
    name: &str,
    install: impl FnOnce() -> Result<bool, Failure>,
) -> Result<PathBuf, Failure> {
    let label = label(name);
    let installed = progress::spin(&format!("Installing {label}…"), install);
    let installed = installed.map_err(|failure| failure.next(&again()))?;
    let path = find(name).filter(|_| installed);
    let failed = || Failure::new(FAILED, format!("{label} didn't install.")).next(&again());
    let path = path.ok_or_else(failed)?;
    done(&shown(name, label, &version(&path)));
    Ok(path)
}

/// This setup again, flags included, by the path of this plow, which PATH
/// may lack.
pub(crate) fn again() -> String {
    plow(std::env::args_os().skip(1))
}

/// Setup for `folder`'s own agent, `name` on `number`, otherwise as `asked`.
pub(crate) fn again_as(folder: &Path, name: &str, number: &str, asked: &SetupArgs) -> String {
    let flag = |flag: &str, value: &Path| {
        let mut word = OsString::from(format!("--{flag}="));
        word.push(value);
        word
    };
    let mut words = vec![
        "setup".into(),
        flag("folder", folder),
        flag("name", Path::new(name)),
        flag("line", Path::new(number)),
    ];
    let dirs = [
        ("latch-state-dir", &asked.latch_state_dir),
        ("credentials-dir", &asked.credentials_dir),
    ];
    for (name, dir) in dirs {
        // Whole, as it may be run in another folder.
        let dir = (dir.iter()).map(|dir| std::path::absolute(dir).unwrap_or(dir.clone()));
        words.extend(dir.map(|dir| flag(name, &dir)));
    }
    words.extend(asked.yes.then(|| "--yes".into()));
    words.extend(asked.tools_as_is.then(|| "--tools-as-is".into()));
    plow(words)
}

/// This plow with `words`, for a shell. Given a login of its own, as by the
/// app, it's with the latch found now, which a new shell's PATH may lack.
fn plow(words: impl IntoIterator<Item = OsString>) -> String {
    let plow = std::env::current_exe().map_or("plow".into(), |plow| quoted(&plow));
    let words = words.into_iter().map(|word| match word.to_str() {
        Some(word) if plain(word) => word.into(),
        _ => quoted(Path::new(&word)),
    });
    let latch = background::LATCH_STATE.get().and_then(|_| find("latch"));
    let path = latch.map(|latch| {
        let dir = latch.parent().expect("a file in a folder");
        format!("PATH={}:\"$PATH\"", quoted(dir))
    });
    path.into_iter()
        .chain([plow])
        .chain(words)
        .collect::<Vec<_>>()
        .join(" ")
}

/// `name` in a folder on PATH, else in ~/.local/bin, where the installers
/// put it whether or not PATH has it yet; absolute, so it runs from any folder.
fn find(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::home_dir().unwrap_or_default();
    // Where installers put programs a fresh shell's PATH may lack (some
    // Macs have tmux from pixi), as kitchen looks for them too.
    let installed = [".local/bin", ".pixi/bin"].map(|dir| home.join(dir));
    let mut files = std::env::split_paths(&path)
        .chain(installed)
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
        say("  Your browser is opening. Sign in to Claude there, then come back.");
        let _ = Command::new(claude)
            .args(["auth", "login"])
            .stderr(std::io::stdout())
            .status();
        if !status() {
            let message = format!(
                "Claude Code is not signed in, and the {HARNESS} needs it to start the agent"
            );
            return Err(Failure::new(NEEDS_SETUP, message).next(&login));
        }
    }
    done("Signed in to Claude");
    let empty = private_folder()?;
    let answered = progress::spin("Making sure Claude can answer…", || {
        run_logged(
            Command::new(claude)
                .args(["-p", "Reply with OK."])
                .current_dir(empty.path())
                // A plow plugin installed for every folder must not receive the agent's chats here.
                .env("PLOW_RECEIVE", "off"),
        )
    });
    if !answered {
        // A key in the environment wins over the login; a new login cannot fix it.
        let keys = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];
        let key = keys.into_iter().find(|key| std::env::var_os(key).is_some());
        let fix = key.map_or(login, |key| format!("unset {key}, then run {}", again()));
        let message = "Claude Code is signed in but could not answer a request";
        return Err(Failure::new(NEEDS_SETUP, message.into()).next(&fix));
    }
    done("Claude is ready");
    Ok(())
}

/// Claude Code's user config: in $CLAUDE_CONFIG_DIR, else in `home`.
fn claude_config(home: &Path) -> PathBuf {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
    dir.map_or(home.into(), PathBuf::from).join(".claude.json")
}

/// Claude Code's first-run questions, answered ahead for an agent's or
/// team's session: onboarding is done, and the text style is Claude Code's
/// default where none was chosen. `created`, a folder plow has just made in
/// ~/Plow/agents, is trusted too; Claude Code asks about any other.
pub(crate) fn claude_first_run_done(created: Option<&Path>) -> Result<(), Failure> {
    let home = std::env::home_dir().unwrap_or_default();
    let real = created.map(Path::canonicalize).transpose();
    let real = real.map_err(|e| {
        Failure::new(FAILED, "Can't find the new folder.".into()).detail("cause", e.to_string())
    })?;
    answer_first_run(&claude_config(&home), real.as_deref())
}

/// `claude_first_run_done` in `config`, trusting `trusted`, if any.
fn answer_first_run(config: &Path, trusted: Option<&Path>) -> Result<(), Failure> {
    change_claude_config(config, trusted, |settings| {
        settings["hasCompletedOnboarding"] = true.into();
        if settings["theme"].is_null() {
            settings["theme"] = "dark".into();
        }
    })
}

/// Changes `config`, Claude Code's `.claude.json`, by `more`, and trusts
/// `folder` (its real path) in it, if given. Every other key is kept, with
/// what Claude Code saves meanwhile, and the file is replaced whole, only
/// when something changes, private to this user: it can hold credentials.
fn change_claude_config(
    config: &Path,
    folder: Option<&Path>,
    more: impl Fn(&mut Value),
) -> Result<(), Failure> {
    // A linked config is changed where it is, not replaced by a copy; one
    // linked to nothing is not made anew in the link's place.
    let linked = config.symlink_metadata().is_ok();
    let config = &config.canonicalize().unwrap_or(config.to_path_buf());
    let not_json = || {
        let message = format!(
            "{} is not Claude Code's JSON; fix or move it.",
            config.display()
        );
        Failure::new(FAILED, message)
    };
    let read = std::fs::read(config);
    let mut settings = match &read {
        Ok(text) => {
            serde_json::from_slice(text).map_err(|e| not_json().detail("cause", e.to_string()))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !linked => serde_json::json!({}),
        Err(e) => {
            let failure = Failure::new(FAILED, format!("Can't read {}.", config.display()));
            return Err(failure.detail("cause", e.to_string()));
        }
    };
    let key = folder.map(Path::to_string_lossy);
    let object_or_none = |value: &Value| value.is_null() || value.is_object();
    let projects = &settings["projects"];
    let project = key.as_deref().map_or(&Value::Null, |key| &projects[key]);
    if !settings.is_object() || !object_or_none(projects) || !object_or_none(project) {
        return Err(not_json());
    }
    let before = settings.clone();
    more(&mut settings);
    if let Some(key) = key.as_deref() {
        settings["projects"][key]["hasTrustDialogAccepted"] = true.into();
    }
    if settings == before {
        return Ok(());
    }
    let cant_write = |e| crate::cant_write(config, e);
    let text = serde_json::to_string_pretty(&settings).expect("JSON") + "\n";
    let staged = std::fs::create_dir_all(config.parent().expect("a file in a folder"))
        .and_then(|()| crate::stage(config, text.as_bytes()))
        .map_err(cant_write)?;
    // Claude Code documents no lock for this file, so what it saves between
    // this read and the rename right after is still lost.
    if std::fs::read(config).ok() != read.ok() {
        return change_claude_config(config, folder, more);
    }
    staged
        .persist(config)
        .map(drop)
        .map_err(|e| cant_write(e.error))
}

/// `path` as one POSIX shell word.
pub(crate) fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;

    #[test]
    fn what_setup_will_install_is_named_in_the_terminals_own_text_color() {
        paint::set_color(true);
        let line = wanted("agent harness (kitchen)", "starts your agent");
        paint::set_color(false);
        // Bold, with no color of its own: a fixed white vanishes on a light
        // background, a fixed black on a dark one.
        assert!(
            line.contains("\x1b[0;1magent harness (kitchen)\x1b[0m"),
            "{line:?}"
        );
    }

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
        answer_first_run(&config, Some(Path::new("/a"))).unwrap();
        // A linked config stays linked; what it leads to changes.
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&config, &link).unwrap();
        answer_first_run(&link, Some(Path::new("/b c"))).unwrap();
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
        answer_first_run(&config, Some(Path::new("/a"))).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        assert_eq!(after["theme"], "dark");
    }

    #[test]
    fn what_claude_saves_while_its_config_is_changed_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        std::fs::write(&config, "{}").unwrap();
        change_claude_config(&config, Some(Path::new("/a")), |_| {
            std::fs::write(&config, r#"{"theme": "light"}"#).unwrap();
        })
        .unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        let trusted = json!({"/a": {"hasTrustDialogAccepted": true}});
        assert_eq!(after, json!({"theme": "light", "projects": trusted}));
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
            let failed = answer_first_run(&config, Some(Path::new("/a"))).unwrap_err();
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
        assert!(answer_first_run(&link, Some(Path::new("/a"))).is_err());
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    }
}
