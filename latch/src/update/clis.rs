//! `latch clis NAME`: what teams run on, which the Mac app keeps beside latch
//! in ~/.local/bin: kitchen, plow, tmux and Claude Code.
//!
//! A missing kitchen or plow is installed by its release's install.sh, run
//! only once the release's signed `SHA256SUMS` lists it, as `plow setup`
//! installs them. An older one is updated: kitchen by `kitchen update`; plow,
//! which has no updater of its own, by its newer release's install.sh. Never
//! plow's interactive setup.
//!
//! tmux and Claude Code found on PATH are the owner's and stay, unless that
//! Claude Code is too old for kitchen. A missing tmux is the tmux project's own build,
//! pinned here: Homebrew would ask for a password. Claude Code comes from its
//! own installer, which never signs in.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minisign_verify::PublicKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::process::Command;

use super::{Source, TOOL_WITHIN, fetch, io_failure, run_installer, tool};
use crate::failure::{Failure, code};
use crate::state::{StateDir, to_hex};

/// The tmux installed where there is none, and its archive's sha256.
const TMUX: (&str, &str) = if cfg!(target_arch = "aarch64") {
    (
        "https://github.com/tmux/tmux-builds/releases/download/v3.8a/tmux-3.8a-macos-arm64.tar.gz",
        "548ea629c0439c44d8fdae413af509aa26e1ede9fc579fd9bdd731ef7d918aa9",
    )
} else {
    (
        "https://github.com/tmux/tmux-builds/releases/download/v3.8a/tmux-3.8a-macos-x86_64.tar.gz",
        "d672f75b75151c27554ba0bd2ed18077db3d4117546381ec38ae5e669b2a2aba",
    )
};

/// Claude Code's installer, and the sha256 of the one reviewed here, which
/// checks what it downloads against its release's manifest.
const CLAUDE_INSTALLER: (&str, &str) = (
    "https://claude.ai/install.sh",
    "2c5506d110560bf618bbe88f678f2c2a0047c86a9c6585fc84976120b1de0b44",
);

/// The oldest Claude Code kitchen can use: the version its CI tests.
const CLAUDE_OLDEST: [u64; 3] = [2, 1, 337];

/// How long one program may take, as the app's setup waits on it: a stalled
/// download must end in an error. Claude Code alone is over 300 MB.
const WITHIN: Duration = Duration::from_secs(30 * 60);

/// A program's releases under its source's URL: `latest`, its `latest.json`,
/// and each release's files in `folder/<tag>/`, the signatures among them.
pub(super) struct Cli {
    pub(super) source: Source,
    pub(super) latest: &'static str,
    pub(super) folder: &'static str,
    /// Whether it updates itself (`NAME update`); else its installer runs again.
    pub(super) updates_itself: bool,
    /// The installer's arguments for release `tag`.
    pub(super) arguments: fn(&str) -> Vec<String>,
}

/// `latch clis NAME`, or `check`: what a team lacks here. A latch built from
/// a checkout only checks: it leaves them alone, as it never updates itself.
pub async fn ensure(state: &StateDir, name: &str) -> Result<Value, Failure> {
    let home = std::env::home_dir().unwrap_or_default();
    let path = std::env::var_os("PATH").unwrap_or_default();
    if name == "check" {
        return Ok(json!({"missing": missing(&home, &path).await}));
    }
    if super::current().is_none() {
        let message = "this latch was built from a checkout; it leaves teams' tools as they are";
        return Err(Failure::new(code::local_build, message.into()));
    }
    let ensured = async {
        match name {
            "kitchen" => Cli::kitchen().ensure(state, &home).await,
            "plow" => Cli::plow().ensure(state, &home).await,
            "tmux" => tmux(TMUX, &home, &path).await,
            _ => claude(state, CLAUDE_INSTALLER, &home, &path).await,
        }
    };
    tokio::time::timeout(WITHIN, ensured)
        .await
        .unwrap_or_else(|_| {
            let message = format!(
                "{name} did not install in {} minutes",
                WITHIN.as_secs() / 60
            );
            Err(Failure::new(code::timed_out, message))
        })
}

/// What kitchen needs to start a team's lead, if this Mac lacks it: its
/// tools, a Claude Code it can use, or that one's sign-in.
pub(super) async fn missing(home: &Path, path: &OsStr) -> Option<&'static str> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Status {
        logged_in: bool,
    }
    let tools = ["kitchen", "plow", "tmux"];
    if tools.iter().any(|name| find(name, home, path).is_none()) {
        return Some("tools");
    }
    if !claude_is_current(home, path).await {
        return Some("claude");
    }
    let status = claude_says(&["auth", "status"], home, path).await;
    let status = status.and_then(|said| serde_json::from_slice::<Status>(&said).ok());
    (!status.is_some_and(|status| status.logged_in)).then_some("claude_sign_in")
}

/// The program `name` in `home`'s ~/.local/bin, else on `path`.
fn find(name: &str, home: &Path, path: &OsStr) -> Option<PathBuf> {
    std::iter::once(home.join(".local/bin"))
        .chain(std::env::split_paths(path))
        .map(|folder| folder.join(name))
        .find(|file| {
            file.metadata()
                .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
        })
}

/// tmux, from the archive at `url` if there is none.
pub(super) async fn tmux(
    (url, sha256): (&str, &str),
    home: &Path,
    path: &OsStr,
) -> Result<Value, Failure> {
    if find("tmux", home, path).is_none() {
        let archive = pinned(url, sha256).await?;
        let dir = tempfile::tempdir_in(home).map_err(|err| io_failure("a download folder", err))?;
        let file = dir.path().join("tmux.tar.gz");
        std::fs::write(&file, &archive).map_err(|err| io_failure("tmux.tar.gz", err))?;
        let args = ["-xzf".as_ref(), file.as_os_str(), "-C".as_ref()];
        let args = [&args[..], &[dir.path().as_os_str(), "tmux".as_ref()]].concat();
        tool("tar", &args, TOOL_WITHIN).await?;
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin)
            // A link, unlike a rename, never replaces a file already there.
            .and_then(|()| std::fs::hard_link(dir.path().join("tmux"), bin.join("tmux")))
            .map_err(|err| io_failure("~/.local/bin/tmux", err))?;
    }
    Ok(json!({"name": "tmux"}))
}

/// The file at `url`, refused unless its sha256 is `sha256`.
async fn pinned(url: &str, sha256: &str) -> Result<Vec<u8>, Failure> {
    let bytes = fetch(url, None).await?;
    if to_hex(&Sha256::digest(&bytes)) != sha256 {
        let message = format!("The download from {url} didn't match the expected checksum.");
        return Err(Failure::new(code::bad_download, message));
    }
    Ok(bytes)
}

/// Claude Code, from its installer at `url` if there is none, or only one
/// older than `CLAUDE_OLDEST`; the installer runs only if its sha256 is `sha256`.
pub(super) async fn claude(
    state: &StateDir,
    (url, sha256): (&str, &str),
    home: &Path,
    path: &OsStr,
) -> Result<Value, Failure> {
    if !claude_is_current(home, path).await {
        let installer = pinned(url, sha256).await?;
        let (_dir, mut command) = script("bash", &installer, home)?;
        run_installer(state, &mut command, "Claude Code's install.sh").await?;
        if !claude_is_current(home, path).await {
            let [major, minor, patch] = CLAUDE_OLDEST;
            let message =
                format!("{url} ran, but left no Claude Code {major}.{minor}.{patch} or newer");
            return Err(Failure::new(code::install_failed, message));
        }
    }
    Ok(json!({"name": "claude"}))
}

/// Whether the Claude Code found says a version (`2.1.355 (Claude Code)`)
/// kitchen can use.
async fn claude_is_current(home: &Path, path: &OsStr) -> bool {
    let said = claude_says(&["--version"], home, path).await;
    let text = String::from_utf8_lossy(said.as_deref().unwrap_or_default());
    let version = text.split_whitespace().next().unwrap_or_default();
    let numbers: Vec<u64> = version.split('.').map_while(|n| n.parse().ok()).collect();
    numbers.len() == 3 && numbers[..] >= CLAUDE_OLDEST[..]
}

/// What the Claude Code found prints for `args`, if it works, within 30
/// seconds.
async fn claude_says(args: &[&str], home: &Path, path: &OsStr) -> Option<Vec<u8>> {
    let mut command = Command::new(find("claude", home, path)?);
    let run = command.args(args).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(30), run).await;
    let out = out.ok()?.ok()?;
    out.status.success().then_some(out.stdout)
}

/// `shell` running the installer `script` from a folder of its own in
/// `home`, which goes with the `TempDir`.
fn script(
    shell: &str,
    script: &[u8],
    home: &Path,
) -> Result<(tempfile::TempDir, Command), Failure> {
    let dir = tempfile::tempdir_in(home).map_err(|err| io_failure("a download folder", err))?;
    let path = dir.path().join("install.sh");
    std::fs::write(&path, script).map_err(|err| io_failure("install.sh", err))?;
    let mut command = Command::new(shell);
    command.arg(&path).env("HOME", home).kill_on_drop(true);
    Ok((dir, command))
}

impl Cli {
    pub(super) fn kitchen() -> Cli {
        let key = "RWSedcUWMQFtSqUudjZcwrlSNZhdpiJg41KYmGVXvc9oR1B8+ww7f4eF";
        Cli {
            source: Source {
                url: "https://github.com/plow-pbc/kitchen/releases".into(),
                program: "kitchen",
                key: PublicKey::from_base64(key).expect("kitchen's release key is valid"),
                signer: None,
            },
            latest: "latest/download/latest.json",
            folder: "download",
            updates_itself: true,
            arguments: |_| Vec::new(),
        }
    }

    pub(super) fn plow() -> Cli {
        Cli {
            source: Source {
                program: "plow",
                ..Source::releases()
            },
            latest: "plow/latest.json",
            folder: "releases",
            updates_itself: false,
            arguments: |tag| vec![tag.into(), "--no-setup".into()],
        }
    }

    /// It in `home`'s ~/.local/bin, installed or updated first if need be.
    pub(super) async fn ensure(&self, state: &StateDir, home: &Path) -> Result<Value, Failure> {
        let name = self.source.program;
        let path = home.join(".local/bin").join(name);
        let tag = self.latest().await?;
        // The retired Python kitchen's link into its `claude-kitchen` uv
        // tool says no build, and Kitchen's installer won't replace it.
        let retired = std::fs::read_link(&path)
            .is_ok_and(|target| target.ends_with("claude-kitchen/bin/kitchen"));
        let newest = build_in(&tag);
        if retired || !path.is_file() {
            self.install(state, home, &tag, retired.then_some(&path))
                .await?;
        } else if super::newer(newest, build(&path).await?) {
            match self.updates_itself {
                true => {
                    run_installer(
                        state,
                        Command::new(&path).arg("update").kill_on_drop(true),
                        &format!("{name} update"),
                    )
                    .await?
                }
                false => self.install(state, home, &tag, None).await?,
            }
        }
        let build = build(&path).await?;
        Ok(json!({"name": name, "build": build}))
    }

    /// The newest release's tag, as its `latest.json` names it, signed as
    /// that release in the release's own folder.
    async fn latest(&self) -> Result<String, Failure> {
        let bytes = self.source.get(self.latest).await?;
        let tag = serde_json::from_slice::<Value>(&bytes).unwrap_or_default()["tag"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| {
                Failure::new(
                    code::bad_release,
                    format!("{} names no release", self.latest),
                )
            })?;
        let signature = format!("{}/{tag}/latest.json.minisig", self.folder);
        self.source
            .check(self.latest, &bytes, &signature, &tag)
            .await?;
        Ok(tag)
    }

    /// Runs release `tag`'s install.sh, once its signed `SHA256SUMS` lists
    /// it, removing the link `replacing` just before (its target stays).
    async fn install(
        &self,
        state: &StateDir,
        home: &Path,
        tag: &str,
        replacing: Option<&Path>,
    ) -> Result<(), Failure> {
        let folder = format!("{}/{tag}", self.folder);
        let bytes = self
            .source
            .download(&folder, tag, "install.sh", None)
            .await?;
        let (_dir, mut command) = script("sh", &bytes, home)?;
        command
            .args((self.arguments)(tag))
            // A shell whose profiles plow's installer doesn't know: PATH in
            // them is the choice of the owner's own install, not the app's.
            .env("SHELL", "/bin/sh");
        if let Some(link) = replacing {
            std::fs::remove_file(link)
                .map_err(|err| io_failure(&link.display().to_string(), err))?;
        }
        run_installer(state, &mut command, &format!("{tag}'s install.sh")).await
    }
}

/// The build number `program --version` gives, as `kitchen 0.1.0 (37)` or
/// plow's `{"version": "0.1.0 (15): …"}`; none for a local build, which
/// says `local`. A release from before plow numbered its builds (`0.1.0
/// (commit …)`) is build 0, older than any. One that can't say its version
/// fails.
async fn build(program: &Path) -> Result<Option<u64>, Failure> {
    let what = format!("{} --version", program.display());
    let out = Command::new(program)
        .arg("--version")
        .output()
        .await
        .map_err(|err| io_failure(&what, err))?;
    if !out.status.success() {
        return Err(Failure::new(code::tool_failed, format!("{what} failed")));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let number = |text: &str| {
        let (_, after) = text.split_once('(')?;
        after.split_once(')')?.0.parse().ok()
    };
    Ok(number(&text).or((!text.contains("local")).then_some(0)))
}

/// A release tag's build number, `v0.1.0-37` or `plow-v0.1.0-15`.
fn build_in(tag: &str) -> Option<u64> {
    tag.rsplit_once('-')?.1.parse().ok()
}
