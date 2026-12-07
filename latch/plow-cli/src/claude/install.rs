//! `plow install claude` and `plow uninstall claude`, through Claude Code's
//! own CLI, which edits its own config.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::ValueEnum;
use serde_json::{Value, json};

use crate::failure::{CLAUDE_FAILED, CLAUDE_NOT_FOUND, DEBUG_BUILD, FAILED, Failure, NO_PLOW_NAME};

/// Claude Code's config scopes: `user` for every folder, `local` and
/// `project` for the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Scope {
    User,
    Local,
    Project,
}

impl Scope {
    fn name(self) -> &'static str {
        match self {
            Scope::User => "user",
            Scope::Local => "local",
            Scope::Project => "project",
        }
    }
}

/// The plugin, a marketplace of one, as paths under the folder it is
/// written to.
const PLUGIN: [(&str, &str); 5] = [
    (
        ".claude-plugin/marketplace.json",
        include_str!("../../claude/.claude-plugin/marketplace.json"),
    ),
    (
        "plow/.claude-plugin/plugin.json",
        include_str!("../../claude/plow/.claude-plugin/plugin.json"),
    ),
    (
        "plow/hooks/hooks.json",
        include_str!("../../claude/plow/hooks/hooks.json"),
    ),
    (
        "plow/hooks/deliver.ts",
        include_str!("../../claude/plow/hooks/deliver.ts"),
    ),
    (
        "plow/types/index.d.ts",
        include_str!("../../claude/plow/types/index.d.ts"),
    ),
];

const RESTART: &str = "Restart running Claude Code sessions (/exit, then claude --resume).";

pub fn install(scope: Scope) -> Result<Value, Failure> {
    if cfg!(debug_assertions) {
        return Err(Failure::new(
            DEBUG_BUILD,
            "This is a debug build of plow, which every Claude Code session would start.",
        )
        .next("cargo build --release -p plow-cli"));
    }
    let exe = std::env::current_exe().map_err(|e| {
        Failure::new(FAILED, "Can't tell where plow is.").detail("cause", e.to_string())
    })?;
    let plow = plow_named(&exe)?;
    install_with(Path::new("claude"), &plow, &super::home(), scope)
}

pub fn uninstall(scope: Scope) -> Result<Value, Failure> {
    uninstall_with(Path::new("claude"), scope)
}

/// The path Claude Code starts plow by. Its file name is `plow`, so the
/// server is `plow mcp claude` however this executable is linked, and it
/// is the link the installer keeps, not the file behind it, so it outlives
/// an update.
fn plow_named(exe: &Path) -> Result<PathBuf, Failure> {
    if exe.file_name().is_some_and(|name| name == "plow") {
        return Ok(exe.to_path_buf());
    }
    let beside = exe.with_file_name("plow");
    let same = |path: &Path| fs::canonicalize(path).ok();
    if same(&beside).is_some_and(|it| Some(it) == same(exe)) {
        return Ok(beside);
    }
    Err(Failure::new(
        NO_PLOW_NAME,
        format!(
            "{} is not named plow, and no plow beside it is the same program.",
            exe.display()
        ),
    )
    .next("Run plow install claude through the plow command."))
}

fn install_with(claude: &Path, plow: &Path, home: &Path, scope: Scope) -> Result<Value, Failure> {
    let plugin = home.join("claude").join("plugin");
    for (path, text) in PLUGIN {
        write(&plugin.join(path), text)?;
    }
    let scope_name = scope.name();
    // Removed first, so an install replaces what an earlier one registered.
    clear(claude, &["mcp", "remove", "-s", scope_name, "plow"])?;
    // The name goes before `-e`, which takes every word up to `--`.
    let mut add = vec!["mcp", "add", "-s", scope_name, "plow"];
    let home_env = format!("PLOW_HOME={}", home.display());
    if std::env::var_os("PLOW_HOME").is_some() {
        add.extend(["-e", &home_env]);
    }
    let plow = plow.to_string_lossy();
    add.extend(["--", &plow, "mcp", "claude"]);
    run(claude, &add)?;
    // Installed again, so Claude Code reads the plugin's files afresh.
    clear(
        claude,
        &["plugin", "uninstall", "-s", scope_name, "plow@plow"],
    )?;
    clear(
        claude,
        &[
            "plugin",
            "marketplace",
            "remove",
            "--scope",
            scope_name,
            "plow",
        ],
    )?;
    let marketplace = plugin.to_string_lossy();
    run(
        claude,
        &[
            "plugin",
            "marketplace",
            "add",
            "--scope",
            scope_name,
            &marketplace,
        ],
    )?;
    run(
        claude,
        &["plugin", "install", "-s", scope_name, "plow@plow"],
    )?;
    Ok(json!({
        "target": "claude",
        "scope": scope_name,
        "plugin": plugin,
        "restart_required": true,
        "next": RESTART,
    }))
}

/// Nothing there to remove is fine.
fn uninstall_with(claude: &Path, scope: Scope) -> Result<Value, Failure> {
    let scope_name = scope.name();
    clear(claude, &["mcp", "remove", "-s", scope_name, "plow"])?;
    clear(
        claude,
        &["plugin", "uninstall", "-s", scope_name, "plow@plow"],
    )?;
    clear(
        claude,
        &[
            "plugin",
            "marketplace",
            "remove",
            "--scope",
            scope_name,
            "plow",
        ],
    )?;
    Ok(json!({
        "target": "claude",
        "scope": scope_name,
        "restart_required": true,
        "next": RESTART,
    }))
}

fn write(path: &Path, text: &str) -> Result<(), Failure> {
    let written = fs::create_dir_all(path.parent().expect("each file is in a folder"))
        .and_then(|()| fs::write(path, text));
    written.map_err(|e| {
        Failure::new(FAILED, format!("Can't write {}.", path.display()))
            .detail("cause", e.to_string())
    })
}

/// Run `claude` with `args`; it must succeed. What it says is kept, never
/// printed: it goes in the failure.
fn run(claude: &Path, args: &[&str]) -> Result<(), Failure> {
    let ran = start(claude, args)?;
    if ran.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(if ran.stderr.is_empty() {
        &ran.stdout
    } else {
        &ran.stderr
    });
    Err(Failure::new(
        CLAUDE_FAILED,
        format!("`claude {}` failed.", args.join(" ")),
    )
    .detail("said", said.trim()))
}

/// Run a removal, which fails when there is nothing to remove: only a
/// `claude` that can't be started is an error.
fn clear(claude: &Path, args: &[&str]) -> Result<(), Failure> {
    start(claude, args).map(drop)
}

fn start(claude: &Path, args: &[&str]) -> Result<std::process::Output, Failure> {
    Command::new(claude).args(args).output().map_err(|e| {
        Failure::new(
            CLAUDE_NOT_FOUND,
            "Can't run Claude Code's `claude` command.",
        )
        .next("Install Claude Code, then run plow install claude again.")
        .detail("cause", e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    /// A stand-in `claude` that logs each command line and fails the ones
    /// whose first words are in `fails`.
    fn fake_claude(dir: &Path, fails: &str) -> PathBuf {
        let path = dir.join("claude");
        let log = dir.join("calls");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in {fails}) echo nope >&2; exit 1;; esac\n",
            log.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn calls(dir: &Path) -> Vec<String> {
        fs::read_to_string(dir.join("calls"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn install_writes_the_plugin_and_registers_plow_by_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake_claude(dir.path(), "nothing");
        let home = dir.path().join("home");
        let done = install_with(&claude, Path::new("/opt/bin/plow"), &home, Scope::User).unwrap();

        let plugin = home.join("claude/plugin");
        assert_eq!(done["plugin"], json!(plugin));
        assert_eq!(done["restart_required"], json!(true));
        for (path, text) in PLUGIN {
            assert_eq!(fs::read_to_string(plugin.join(path)).unwrap(), text);
        }
        let calls = calls(dir.path());
        assert!(
            calls
                .iter()
                .any(|c| c.ends_with("plow -- /opt/bin/plow mcp claude")),
            "{calls:?}"
        );
        assert_eq!(calls.last().unwrap(), "plugin install -s user plow@plow");
    }

    #[test]
    fn a_failing_claude_command_is_one_error_with_what_it_said() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake_claude(dir.path(), "plugin\\ install*");
        let home = dir.path().join("home");
        let failed =
            install_with(&claude, Path::new("/opt/bin/plow"), &home, Scope::Local).unwrap_err();
        assert_eq!(failed.code.name, "claude_failed");
        assert_eq!(failed.details["said"], json!("nope"));
    }

    #[test]
    fn uninstall_with_nothing_installed_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake_claude(dir.path(), "*");
        let done = uninstall_with(&claude, Scope::Project).unwrap();
        assert_eq!(done["scope"], json!("project"));
        assert_eq!(calls(dir.path()).len(), 3);
    }

    #[test]
    fn without_claude_installing_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("no-claude");
        let failed = install_with(
            &missing,
            Path::new("/opt/bin/plow"),
            dir.path(),
            Scope::User,
        )
        .unwrap_err();
        assert_eq!(failed.code.name, "claude_not_found");
    }

    #[test]
    fn plow_is_registered_by_a_name_that_is_plow() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("latch");
        fs::write(&real, "").unwrap();
        assert_eq!(plow_named(&real).unwrap_err().code.name, "no_plow_name");

        symlink(&real, dir.path().join("plow")).unwrap();
        assert_eq!(plow_named(&real).unwrap(), dir.path().join("plow"));
        let link = dir.path().join("plow");
        assert_eq!(plow_named(&link).unwrap(), link);
    }
}
