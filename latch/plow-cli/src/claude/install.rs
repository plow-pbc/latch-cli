//! `plow install claude` and `plow uninstall claude`, through Claude Code's
//! own CLI, which edits its own config.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use clap::ValueEnum;
use serde_json::{Value, json};

use crate::failure::{CLAUDE_NOT_FOUND, FAILED, Failure};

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
    // Before the hooks that import it, so a write cut short never leaves
    // deliver.ts importing a module that isn't there.
    (
        "plow/hooks/latch.ts",
        include_str!("../../claude/plow/hooks/latch.ts"),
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
    (
        "plow/skills/latch/SKILL.md",
        include_str!("../../claude/plow/skills/latch/SKILL.md"),
    ),
];

const RESTART: &str = "Restart running Claude Code sessions (/exit, then claude --resume).";
const INSTALLED: &str = "In this folder, start or resume Claude Code with plow on its PATH and the agent's PLOW_HOME, if configured: plow's server and the plugin take both from the session. Run claude to start, or use /exit then claude --resume if it's already open.";

pub fn install(scope: Scope) -> Result<Value, Failure> {
    install_with(Path::new("claude"), &super::home(), scope)
}

/// Writes the plugin and says which folder it is, registering nothing.
pub fn write_files() -> Result<Value, Failure> {
    // Whole, for a harness that starts Claude Code from another folder.
    let home = std::path::absolute(super::home())
        .map_err(|e| Failure::new(FAILED, format!("cannot find plow's folder: {e}")))?;
    let plugin = write_plugin(&home)?.join("plow");
    Ok(json!({
        "target": "claude",
        "plugin_dir": plugin,
        "next": "Start Claude Code with --plugin-dir and plugin_dir, plow on its PATH, and this PLOW_HOME, if set, as an absolute path.",
    }))
}

pub fn uninstall(scope: Scope) -> Result<Value, Failure> {
    uninstall_with(Path::new("claude"), scope)
}

fn install_with(claude: &Path, home: &Path, scope: Scope) -> Result<Value, Failure> {
    let plugin = write_plugin(home)?;
    let scope = scope.name();
    // What an earlier install registered goes first, and Claude Code reads
    // the plugin's files afresh. The plugin brings its own MCP server.
    remove(claude, scope)?;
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
        "next": INSTALLED,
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
    // `not_installed_at_scope`: installed, but for another folder or scope.
    matches!(
        code,
        Some("not_installed" | "not_installed_at_scope" | "not_configured")
    )
}

/// Writes plow's plugin under `home` as this plow has it, and returns its
/// folder. Claude Code reads the plugin from there, so this is all an
/// installed plugin needs to match an updated plow. A file that already
/// matches is left alone; one that doesn't is replaced whole, so a session
/// starting meanwhile never reads half of it.
pub(crate) fn write_plugin(home: &Path) -> Result<PathBuf, Failure> {
    let plugin = home.join("claude").join("plugin");
    for (path, text) in PLUGIN {
        let path = plugin.join(path);
        if fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            write(&path, text)?;
        }
    }
    Ok(plugin)
}

fn write(path: &Path, text: &str) -> Result<(), Failure> {
    let written = fs::create_dir_all(path.parent().expect("each file is in a folder"))
        .and_then(|()| crate::replace_file(path, text.as_bytes()));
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

fn start(claude: &Path, args: &[&str]) -> Result<Output, Failure> {
    Command::new(claude)
        .args(args)
        .output()
        .map_err(claude_not_found)
}

fn claude_not_found(e: std::io::Error) -> Failure {
    Failure::new(
        CLAUDE_NOT_FOUND,
        "Can't run Claude Code's `claude` command.".into(),
    )
    .next("Install Claude Code, then retry the command.")
    .detail("cause", e.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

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

    /// A first install, and one where plow's plugin is installed for
    /// another folder or scope, which is nothing to remove here.
    #[test]
    fn install_writes_the_plugin_and_installs_it_with_its_own_server() {
        let elsewhere = r#""plugin uninstall"*) echo '{"failureCode":"not_installed_at_scope","installedScope":"local"}'; exit 1;;"#;
        for (scope, cases) in [(Scope::User, NOTHING_THERE), (Scope::Local, elsewhere)] {
            let dir = tempfile::tempdir().unwrap();
            let claude = fake_claude(dir.path(), cases);
            let home = dir.path().join("home");
            let done = install_with(&claude, &home, scope).unwrap();

            let plugin = home.join("claude/plugin");
            assert_eq!(done["plugin"], json!(plugin));
            assert_eq!(done["restart_required"], json!(true));
            assert_eq!(done["next"], json!(INSTALLED));
            for (path, text) in PLUGIN {
                assert_eq!(fs::read_to_string(plugin.join(path)).unwrap(), text);
            }
            let calls = calls(dir.path());
            assert!(!calls.iter().any(|c| c.starts_with("mcp add")), "{calls:?}");
            let last = format!("plugin install -s {} plow@plow", scope.name());
            assert_eq!(calls.last().unwrap(), &last);
        }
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
        let failed = install_with(&claude, &home, Scope::Local).unwrap_err();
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
        let failed = install_with(&missing, dir.path(), Scope::User).unwrap_err();
        assert_eq!(failed.code.name, "claude_not_found");
    }
}
