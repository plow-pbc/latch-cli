//! `latch clis`: kitchen and plow, the programs the Mac app keeps beside
//! latch, installed if missing and updated if a newer release is out, each
//! from its own signed releases, as `plow setup` does.
//!
//! Each program's signed `latest.json` names its newest release. One that
//! is installed and older is updated: kitchen by its own `kitchen update`,
//! which also restarts the kitchens it runs; plow by its release's
//! installer, pinned to that release. One that is missing is installed by
//! its release's `install.sh`, run only once the release's signed
//! `SHA256SUMS` lists it; the installer then checks what it downloads in
//! turn. A local build of either (no build number) is left as it is.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use minisign_verify::PublicKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Release, Source, check_signature, io_failure};
use crate::failure::{Failure, code};
use crate::state::{StateDir, to_hex};

/// A program's releases: `latest`, its signed `latest.json`, and each
/// release's files in `folder/<tag>/`, all under its source's URL.
pub(super) struct Cli {
    pub(super) source: Source,
    /// What its tags start with before `v<version>-<build>`.
    pub(super) tag_prefix: &'static str,
    pub(super) latest: &'static str,
    pub(super) folder: &'static str,
    /// Whether an installed one updates itself (`NAME update`); else its
    /// installer installs the newer release over it.
    pub(super) updates_itself: bool,
    /// The installer's arguments for release `tag`.
    pub(super) arguments: fn(&str) -> Vec<String>,
}

fn kitchen() -> Cli {
    let key = "RWSedcUWMQFtSqUudjZcwrlSNZhdpiJg41KYmGVXvc9oR1B8+ww7f4eF";
    Cli {
        source: Source {
            url: "https://github.com/plow-pbc/kitchen/releases".into(),
            program: "kitchen",
            key: PublicKey::from_base64(key).expect("kitchen's release key is valid"),
            signer: None,
        },
        tag_prefix: "",
        latest: "latest/download/latest.json",
        folder: "download",
        updates_itself: true,
        arguments: |_| Vec::new(),
    }
}

fn plow() -> Cli {
    Cli {
        source: Source {
            program: "plow",
            ..Source::releases()
        },
        tag_prefix: "plow-",
        latest: "plow/latest.json",
        folder: "releases",
        updates_itself: false,
        arguments: |tag| vec![tag.into(), "--no-setup".into()],
    }
}

/// `latch clis`: kitchen and plow where they are, on PATH or in
/// ~/.local/bin, or installed into ~/.local/bin. A local latch leaves
/// them alone, as it never updates itself.
pub async fn ensure(state: &StateDir) -> Result<Value, Failure> {
    if super::current().is_none() {
        let message = "this latch was built from a checkout, not released; \
                       it leaves kitchen and plow as they are";
        return Err(Failure::new(code::local_build, message.into()));
    }
    let home = std::env::home_dir()
        .ok_or_else(|| Failure::new(code::failed, "no home folder to install into".into()))?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path)
        .chain([home.join(".local/bin")])
        .collect();
    ensure_all(state, &[kitchen(), plow()], &home, &dirs).await
}

/// Each of `clis`, looked for in `dirs`, its installer run with `home` as
/// HOME. Every one is tried; if any failed, the failure names each.
pub(super) async fn ensure_all(
    state: &StateDir,
    clis: &[Cli],
    home: &Path,
    dirs: &[PathBuf],
) -> Result<Value, Failure> {
    let mut done = Vec::new();
    let mut failed: Option<Failure> = None;
    for cli in clis {
        match cli.ensure(state, home, dirs).await {
            Ok(answer) => done.push(answer),
            Err(mut failure) => {
                failure.message = format!("{}: {}", cli.source.program, failure.message);
                match &mut failed {
                    None => failed = Some(failure),
                    Some(first) => {
                        first.message = format!("{}; {}", first.message, failure.message)
                    }
                }
            }
        }
    }
    match failed {
        Some(failure) => Err(failure),
        None => Ok(json!({ "clis": done })),
    }
}

impl Cli {
    async fn ensure(
        &self,
        state: &StateDir,
        home: &Path,
        dirs: &[PathBuf],
    ) -> Result<Value, Failure> {
        let name = self.source.program;
        let latest = self.latest().await?;
        let action = match find(name, dirs) {
            None => {
                self.install(state, home, &latest, None).await?;
                "installed"
            }
            Some(path) => match build(&path).await {
                Some(build) if build < latest.build => {
                    match self.updates_itself {
                        true => self.update(state, &path).await?,
                        false => self.install(state, home, &latest, path.parent()).await?,
                    }
                    "updated"
                }
                _ => "kept",
            },
        };
        let path = find(name, dirs).ok_or_else(|| {
            let message = format!("{name}'s installer ran, but no {name} is in ~/.local/bin");
            Failure::new(code::install_failed, message)
        })?;
        let build = build(&path).await;
        Ok(json!({"name": name, "path": path, "build": build, "action": action}))
    }

    /// The newest release, as its `latest.json` names it, signed as that
    /// release; the signature is in the release's own folder.
    async fn latest(&self) -> Result<Release, Failure> {
        let bytes = self.source.get(self.latest).await?;
        let tag = serde_json::from_slice::<Value>(&bytes).unwrap_or_default()["tag"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| {
                let message = format!("{} names no release", self.latest);
                Failure::new(code::bad_release, message)
            })?;
        let signature = format!("{}/{tag}/latest.json.minisig", self.folder);
        self.check(self.latest, &bytes, &signature, &tag).await?;
        let mut release = Release::named(tag.strip_prefix(self.tag_prefix).unwrap_or(&tag))?;
        release.tag = tag;
        Ok(release)
    }

    /// `bytes`, downloaded from `path`, signed by `signature` as release `tag`.
    async fn check(
        &self,
        path: &str,
        bytes: &[u8],
        signature: &str,
        tag: &str,
    ) -> Result<(), Failure> {
        let signature = self.source.get(signature).await?;
        let source = &self.source;
        check_signature(&source.key, source.program, bytes, &signature, tag).map_err(|why| {
            let message = format!("{}/{path} {why}; nothing was installed", source.url);
            Failure::new(code::bad_signature, message)
        })
    }

    /// Runs `release`'s install.sh, once its signed `SHA256SUMS` lists it,
    /// into `bin` if given; what it prints goes to trace.log.
    async fn install(
        &self,
        state: &StateDir,
        home: &Path,
        release: &Release,
        bin: Option<&Path>,
    ) -> Result<(), Failure> {
        let tag = &release.tag;
        let folder = format!("{}/{tag}", self.folder);
        let sums_path = format!("{folder}/SHA256SUMS");
        let sums = self.source.get(&sums_path).await?;
        self.check(&sums_path, &sums, &format!("{sums_path}.minisig"), tag)
            .await?;
        let script = self.source.get(&format!("{folder}/install.sh")).await?;
        let listed = format!("{}  install.sh", to_hex(&Sha256::digest(&script)));
        if !String::from_utf8_lossy(&sums)
            .lines()
            .any(|line| line == listed)
        {
            let message = format!(
                "{tag}'s install.sh is not the one its SHA256SUMS lists; nothing was installed"
            );
            return Err(Failure::new(code::bad_download, message));
        }
        let dir = tempfile::tempdir().map_err(|err| io_failure("a download folder", err))?;
        let installer = dir.path().join("install.sh");
        std::fs::write(&installer, &script).map_err(|err| io_failure("install.sh", err))?;
        let mut command = tokio::process::Command::new("sh");
        command
            .arg(&installer)
            .args((self.arguments)(tag))
            .env("HOME", home);
        if let Some(bin) = bin {
            command.arg("--bin-dir").arg(bin);
        }
        self.run(state, &mut command, &format!("{tag}'s install.sh"))
            .await
    }

    /// `path update`: the program's own update to its newest release.
    async fn update(&self, state: &StateDir, path: &Path) -> Result<(), Failure> {
        let what = format!("{} update", self.source.program);
        self.run(
            state,
            tokio::process::Command::new(path).arg("update"),
            &what,
        )
        .await
    }

    async fn run(
        &self,
        state: &StateDir,
        command: &mut tokio::process::Command,
        what: &str,
    ) -> Result<(), Failure> {
        let log = crate::trace::file(state)?;
        let (out, err) = crate::trace::output(&log)?;
        let status = command
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .status()
            .await
            .map_err(|err| io_failure(what, err))?;
        if !status.success() {
            let message = format!(
                "{what} failed; its output is in {}",
                state.path.join(crate::trace::FILE).display()
            );
            return Err(Failure::new(code::install_failed, message));
        }
        Ok(())
    }
}

/// `name` in the first of `dirs` that has it.
fn find(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

/// The build number `program --version` gives, as `kitchen 0.1.0 (37)` or
/// plow's `{"version": "0.1.0 (15): …"}`; none for a local build.
async fn build(program: &Path) -> Option<u64> {
    let out = tokio::process::Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    build_in(&String::from_utf8_lossy(&out.stdout))
}

fn build_in(version: &str) -> Option<u64> {
    let (_, after) = version.split_once('(')?;
    after.split_once(')')?.0.parse().ok()
}
