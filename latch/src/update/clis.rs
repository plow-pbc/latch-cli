//! `latch clis`: kitchen and plow, which the Mac app keeps beside latch in
//! ~/.local/bin. A missing one is installed by its release's install.sh, run
//! only once the release's signed `SHA256SUMS` lists it, as `plow setup`
//! installs them. An older one is updated: kitchen by `kitchen update`; plow,
//! which has no updater of its own, by its newer release's install.sh. Never
//! plow's interactive setup.

use std::path::Path;
use std::process::Stdio;

use minisign_verify::PublicKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Source, check_signature, io_failure};
use crate::failure::{Failure, code};
use crate::state::{StateDir, to_hex};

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

/// `latch clis`. A latch built from a checkout leaves them alone, as it
/// never updates itself.
pub async fn ensure(state: &StateDir) -> Result<Value, Failure> {
    if super::current().is_none() {
        let message =
            "this latch was built from a checkout; it leaves kitchen and plow as they are";
        return Err(Failure::new(code::local_build, message.into()));
    }
    let home = std::env::home_dir().unwrap_or_default();
    let kitchen = Cli {
        source: Source {
            url: "https://github.com/plow-pbc/kitchen/releases".into(),
            program: "kitchen",
            key: PublicKey::from_base64("RWSedcUWMQFtSqUudjZcwrlSNZhdpiJg41KYmGVXvc9oR1B8+ww7f4eF")
                .expect("kitchen's release key is valid"),
            signer: None,
        },
        latest: "latest/download/latest.json",
        folder: "download",
        updates_itself: true,
        arguments: |_| Vec::new(),
    };
    let plow = Cli {
        source: Source {
            program: "plow",
            ..Source::releases()
        },
        latest: "plow/latest.json",
        folder: "releases",
        updates_itself: false,
        arguments: |tag| vec![tag.into(), "--no-setup".into()],
    };
    let mut clis = Vec::new();
    for cli in [kitchen, plow] {
        clis.push(cli.ensure(state, &home).await?);
    }
    Ok(json!({ "clis": clis }))
}

impl Cli {
    /// It in `home`'s ~/.local/bin, installed or updated first if need be.
    pub(super) async fn ensure(&self, state: &StateDir, home: &Path) -> Result<Value, Failure> {
        let name = self.source.program;
        let path = home.join(".local/bin").join(name);
        let tag = self.latest().await?;
        let newest = build_in(&tag);
        if !path.is_file() {
            self.install(state, home, &tag).await?;
        } else if build(&path).await.is_some_and(|build| Some(build) < newest) {
            match self.updates_itself {
                true => {
                    run(
                        state,
                        tokio::process::Command::new(&path).arg("update"),
                        &format!("{name} update"),
                    )
                    .await?
                }
                false => self.install(state, home, &tag).await?,
            }
        }
        let build = build(&path).await;
        Ok(json!({"name": name, "path": path, "build": build}))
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
        self.check(self.latest, &bytes, &signature, &tag).await?;
        Ok(tag)
    }

    async fn check(
        &self,
        path: &str,
        bytes: &[u8],
        signature: &str,
        tag: &str,
    ) -> Result<(), Failure> {
        let signature = self.source.get(signature).await?;
        let Source {
            key, program, url, ..
        } = &self.source;
        check_signature(key, program, bytes, &signature, tag).map_err(|why| {
            let message = format!("{url}/{path} {why}; nothing was installed");
            Failure::new(code::bad_signature, message)
        })
    }

    /// Runs release `tag`'s install.sh, once its signed `SHA256SUMS` lists it.
    async fn install(&self, state: &StateDir, home: &Path, tag: &str) -> Result<(), Failure> {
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
        let path = dir.path().join("install.sh");
        std::fs::write(&path, &script).map_err(|err| io_failure("install.sh", err))?;
        let mut command = tokio::process::Command::new("sh");
        command
            .arg(&path)
            .args((self.arguments)(tag))
            .env("HOME", home);
        run(state, &mut command, &format!("{tag}'s install.sh")).await
    }
}

/// Runs `command`, what it prints going to trace.log.
async fn run(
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
        .await;
    if !status.map_err(|err| io_failure(what, err))?.success() {
        let log = state.path.join(crate::trace::FILE);
        let message = format!("{what} failed; its output is in {}", log.display());
        return Err(Failure::new(code::install_failed, message));
    }
    Ok(())
}

/// The build number `program --version` gives, as `kitchen 0.1.0 (37)` or
/// plow's `{"version": "0.1.0 (15): …"}`; none for a local build.
async fn build(program: &Path) -> Option<u64> {
    let out = tokio::process::Command::new(program)
        .arg("--version")
        .output()
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (_, after) = text.split_once('(')?;
    after.split_once(')')?.0.parse().ok()
}

/// A release tag's build number, `v0.1.0-37` or `plow-v0.1.0-15`.
fn build_in(tag: &str) -> Option<u64> {
    tag.rsplit_once('-')?.1.parse().ok()
}
