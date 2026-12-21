//! `latch clis`: kitchen and plow, which the Mac app keeps beside latch in
//! ~/.local/bin. A missing one is installed by its release's install.sh, run
//! only once the release's signed `SHA256SUMS` lists it, as `plow setup`
//! installs them. An older one is updated: kitchen by `kitchen update`; plow,
//! which has no updater of its own, by its newer release's install.sh. Never
//! plow's interactive setup.

use std::path::Path;

use minisign_verify::PublicKey;
use serde_json::{Value, json};

use super::{Source, io_failure, run_installer};
use crate::failure::{Failure, code};
use crate::state::StateDir;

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
    let mut clis = Vec::new();
    for cli in [Cli::kitchen(), Cli::plow()] {
        clis.push(cli.ensure(state, &home).await?);
    }
    Ok(json!({ "clis": clis }))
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
                        tokio::process::Command::new(&path).arg("update"),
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
        let script = self.source.download(&folder, tag, "install.sh").await?;
        let dir = tempfile::tempdir_in(home).map_err(|err| io_failure("a download folder", err))?;
        let path = dir.path().join("install.sh");
        std::fs::write(&path, &script).map_err(|err| io_failure("install.sh", err))?;
        let mut command = tokio::process::Command::new("sh");
        command
            .arg(&path)
            .args((self.arguments)(tag))
            .env("HOME", home)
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
    let out = tokio::process::Command::new(program)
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
