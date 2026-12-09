//! `plow install claude` and `plow uninstall claude`, through Claude Code's
//! own CLI, which edits its own config.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use clap::ValueEnum;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::failure::{CLAUDE_NOT_FOUND, DEBUG_BUILD, FAILED, Failure};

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
const PLUGIN: [(&str, &str); 7] = [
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
        "plow/hooks/latch.ts",
        include_str!("../../claude/plow/hooks/latch.ts"),
    ),
    (
        "plow/types/index.d.ts",
        include_str!("../../claude/plow/types/index.d.ts"),
    ),
    (
        "plow/skills/latch/SKILL.md",
        include_str!("../../claude/plow/skills/latch/SKILL.md"),
    ),
];

const RESTART: &str = "Restart running Claude Code sessions (/exit, then claude --resume).";

pub fn install(scope: Scope) -> Result<Value, Failure> {
    if cfg!(debug_assertions) {
        return Err(Failure::new(
            DEBUG_BUILD,
            "This is a debug build of plow, which every Claude Code session would start.".into(),
        )
        .next("cargo build --release -p plow-cli"));
    }
    let exe = std::env::current_exe().map_err(|e| {
        Failure::new(FAILED, "Can't tell where plow is.".into()).detail("cause", e.to_string())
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
        FAILED,
        format!(
            "{} is not named plow, and no plow beside it is the same program.",
            exe.display()
        ),
    )
    .next("Run plow install claude through the plow command."))
}

fn install_with(claude: &Path, plow: &Path, home: &Path, scope: Scope) -> Result<Value, Failure> {
    let plugin = write_plugin(home)?;
    let scope = scope.name();
    // What an earlier install registered goes first, and Claude Code reads
    // the plugin's files afresh.
    remove(claude, scope)?;
    // The name goes before `-e`, which takes every word up to `--`.
    let mut add = vec!["mcp", "add", "-s", scope, "plow"];
    let home_env = format!("PLOW_HOME={}", home.display());
    if std::env::var_os("PLOW_HOME").is_some() {
        add.extend(["-e", &home_env]);
    }
    let plow = plow.to_string_lossy();
    add.extend(["--", &plow, "mcp", "claude"]);
    run(claude, &add)?;
    let marketplace = plugin.to_string_lossy();
    run(
        claude,
        &[
            "plugin",
            "marketplace",
            "add",
            "--scope",
            scope,
            &marketplace,
        ],
    )?;
    run(claude, &["plugin", "install", "-s", scope, "plow@plow"])?;
    Ok(json!({
        "target": "claude",
        "scope": scope,
        "plugin": plugin,
        "restart_required": true,
        "next": RESTART,
    }))
}

fn uninstall_with(claude: &Path, scope: Scope) -> Result<Value, Failure> {
    remove(claude, scope.name())?;
    Ok(json!({
        "target": "claude",
        "scope": scope.name(),
        "restart_required": true,
        "next": RESTART,
    }))
}

/// Take plow's MCP entry, plugin and marketplace out of `scope`. A removal
/// fails unless it worked or there was nothing there.
fn remove(claude: &Path, scope: &str) -> Result<(), Failure> {
    let mcp = ["mcp", "remove", "-s", scope, "plow"];
    let ran = start(claude, &mcp)?;
    // `mcp remove` has no `--json`: nothing there is told only in words.
    let none = String::from_utf8_lossy(&ran.stderr).starts_with("No MCP server named \"plow\"");
    if !ran.status.success() && !none {
        return Err(failed(&mcp, &ran));
    }
    let plugin = ["plugin", "uninstall", "-s", scope, "plow@plow", "--json"];
    let marketplace = [
        "plugin",
        "marketplace",
        "remove",
        "--scope",
        scope,
        "plow",
        "--json",
    ];
    for args in [&plugin[..], &marketplace[..]] {
        let ran = start(claude, args)?;
        if !ran.status.success() && !absent(&ran) {
            return Err(failed(args, &ran));
        }
    }
    Ok(())
}

/// Whether a plugin command's `--json` result says there was nothing to
/// remove.
fn absent(ran: &Output) -> bool {
    let said = String::from_utf8_lossy(&ran.stdout);
    let result = said
        .lines()
        .last()
        .and_then(|line| serde_json::from_str::<Value>(line).ok());
    let code = result
        .as_ref()
        .and_then(|result| result["failureCode"].as_str());
    matches!(code, Some("not_installed" | "not_configured"))
}

const MANIFEST: &str = "plow/.claude-plugin/plugin.json";

/// The plugin's version: plow's, and a digest of the plugin's other files,
/// so it changes whenever they do. Claude Code keeps its own copy of the
/// plugin under that version, and copies it again only for a new one.
pub(super) fn plugin_version() -> String {
    let mut digest = Sha256::new();
    for (path, text) in PLUGIN.iter().filter(|(path, _)| *path != MANIFEST) {
        digest.update(path.as_bytes());
        digest.update([0]);
        digest.update(text.as_bytes());
        digest.update([0]);
    }
    let digest: String = (digest.finalize().iter().take(6))
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}+{digest}", env!("CARGO_PKG_VERSION"))
}

/// The plugin's files as written: the manifest with its version.
fn plugin_files() -> Vec<(&'static str, String)> {
    let files = PLUGIN.iter().map(|&(path, text)| match path {
        MANIFEST => {
            let mut manifest: Value = serde_json::from_str(text).expect("the manifest is JSON");
            manifest["version"] = plugin_version().into();
            (path, format!("{manifest}\n"))
        }
        _ => (path, text.to_string()),
    });
    files.collect()
}

/// Writes plow's plugin under `home` as this plow has it, and returns its
/// folder. Claude Code reads the plugin from there, and copies it when it
/// installs or updates it. A file that already matches is left alone.
pub(super) fn write_plugin(home: &Path) -> Result<PathBuf, Failure> {
    let plugin = home.join("claude").join("plugin");
    for (path, text) in plugin_files() {
        let path = plugin.join(path);
        if fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            write(&path, &text)?;
        }
    }
    Ok(plugin)
}

/// Has Claude Code take the plugin's files again, at `scope`, as
/// `write_plugin` left them.
pub(super) fn update_plugin(claude: &Path, scope: Scope) -> Result<(), Failure> {
    run(
        claude,
        &["plugin", "update", "plow@plow", "-s", scope.name()],
    )
}

fn write(path: &Path, text: &str) -> Result<(), Failure> {
    let written = fs::create_dir_all(path.parent().expect("each file is in a folder"))
        .and_then(|()| fs::write(path, text));
    written.map_err(|e| {
        Failure::new(FAILED, format!("Can't write {}.", path.display()))
            .detail("cause", e.to_string())
    })
}

/// Run `claude` with `args`; it must succeed.
fn run(claude: &Path, args: &[&str]) -> Result<(), Failure> {
    let ran = start(claude, args)?;
    match ran.status.success() {
        true => Ok(()),
        false => Err(failed(args, &ran)),
    }
}

/// What `claude` said goes in the failure, never printed.
fn failed(args: &[&str], ran: &Output) -> Failure {
    let said = match ran.stderr.is_empty() {
        true => &ran.stdout,
        false => &ran.stderr,
    };
    Failure::new(FAILED, format!("`claude {}` failed.", args.join(" ")))
        .detail("said", String::from_utf8_lossy(said).trim())
}

/// The plugins Claude Code has installed, as `claude plugin list --json`
/// lists them.
pub(super) fn list_plugins(claude: &Path) -> Result<Vec<Value>, Failure> {
    let args = ["plugin", "list", "--json"];
    let ran = start(claude, &args)?;
    let plugins = ran
        .status
        .success()
        .then(|| serde_json::from_slice(&ran.stdout).ok());
    plugins.flatten().ok_or_else(|| failed(&args, &ran))
}

fn start(claude: &Path, args: &[&str]) -> Result<Output, Failure> {
    Command::new(claude)
        .args(args)
        .output()
        .map_err(claude_not_found)
}

pub(super) fn claude_not_found(e: std::io::Error) -> Failure {
    Failure::new(
        CLAUDE_NOT_FOUND,
        "Can't run Claude Code's `claude` command.".into(),
    )
    .next("Install Claude Code, then retry the command.")
    .detail("cause", e.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    /// A stand-in `claude` that logs each command line, then runs the
    /// first of `cases` (shell `case` arms) its words match; else succeeds.
    fn fake_claude(dir: &Path, cases: &str) -> PathBuf {
        let path = dir.join("claude");
        let log = dir.join("calls");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in\n{cases}\nesac\n",
            log.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Claude Code with nothing of plow's installed, as it answers removals.
    const NOTHING_THERE: &str = r#"mcp\ remove*) echo 'No MCP server named "plow" in user scope' >&2; exit 1;;
"plugin uninstall"*) echo '{"failureCode":"not_installed"}'; exit 1;;
"plugin marketplace remove"*) echo '{"failureCode":"not_configured"}'; exit 1;;"#;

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
        let claude = fake_claude(dir.path(), NOTHING_THERE);
        let home = dir.path().join("home");
        let done = install_with(&claude, Path::new("/opt/bin/plow"), &home, Scope::User).unwrap();

        let plugin = home.join("claude/plugin");
        assert_eq!(done["plugin"], json!(plugin));
        assert_eq!(done["restart_required"], json!(true));
        for (path, text) in plugin_files() {
            assert_eq!(fs::read_to_string(plugin.join(path)).unwrap(), text);
        }
        let manifest: Value =
            serde_json::from_slice(&fs::read(plugin.join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest["version"], json!(plugin_version()));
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
    fn the_latch_skill_says_how_to_cite_a_plow_message_and_takes_no_stance_on_authority() {
        let (_, skill) = PLUGIN[PLUGIN.len() - 1];
        for words in [
            "--intent CHAT/MESSAGE",
            "<plow-message>",
            "`chat`",
            "`message`",
            "latch status",
            "--host",
        ] {
            assert!(skill.contains(words), "{words}");
        }
        let lower = skill.to_lowercase();
        assert!(
            !lower.contains("authority") && !lower.contains("approv"),
            "{skill}"
        );
    }

    #[test]
    fn a_failing_claude_command_is_one_error_with_what_it_said() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake_claude(dir.path(), "\"plugin install\"*) echo nope >&2; exit 1;;");
        let home = dir.path().join("home");
        let failed =
            install_with(&claude, Path::new("/opt/bin/plow"), &home, Scope::Local).unwrap_err();
        assert_eq!(failed.code.name, "failed");
        assert_eq!(failed.details["said"], json!("nope"));
    }

    #[test]
    fn uninstall_with_nothing_installed_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let claude = fake_claude(dir.path(), NOTHING_THERE);
        let done = uninstall_with(&claude, Scope::Project).unwrap();
        assert_eq!(done["scope"], json!("project"));
    }

    #[test]
    fn an_uninstall_whose_removal_fails_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let fails = r#""plugin uninstall"*) echo '{"failureCode":"write_failed"}'; exit 1;;"#;
        let claude = fake_claude(dir.path(), fails);
        let failed = uninstall_with(&claude, Scope::User).unwrap_err();
        assert_eq!(failed.code.name, "failed");
        // So is an MCP removal that fails for any reason but nothing there.
        let dir = tempfile::tempdir().unwrap();
        let claude = fake_claude(dir.path(), r#"mcp\ remove*) echo locked >&2; exit 1;;"#);
        let failed = uninstall_with(&claude, Scope::User).unwrap_err();
        assert_eq!(failed.details["said"], json!("locked"));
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
        assert_eq!(plow_named(&real).unwrap_err().code.name, "failed");

        symlink(&real, dir.path().join("plow")).unwrap();
        assert_eq!(plow_named(&real).unwrap(), dir.path().join("plow"));
        let link = dir.path().join("plow");
        assert_eq!(plow_named(&link).unwrap(), link);
    }
}
