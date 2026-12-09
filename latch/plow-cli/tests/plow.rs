//! Runs the real `plow` binary, to check what an agent sees: one JSON object
//! on stdout, or one JSON error line on stderr whose `exit` is the process's.

use std::process::{Command, Output};

use serde_json::Value;

fn plow(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_plow"))
        .args(args)
        .output()
        .unwrap()
}

/// stdout as the one JSON object it must be, with stderr empty and exit 0.
fn answer(args: &[&str]) -> Value {
    let out = plow(args);
    assert!(out.status.success(), "{args:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The error line, checked to be the only thing printed and to name the exit.
fn error(args: &[&str]) -> Value {
    let out = plow(args);
    assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(stderr.lines().count(), 1, "{args:?}: {stderr}");
    let line: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(line["error"]["exit"], out.status.code().unwrap());
    line["error"].clone()
}

#[test]
fn version_is_json_on_one_line_or_indented_with_the_same_content() {
    let compact = plow(&["--version"]);
    assert_eq!(String::from_utf8_lossy(&compact.stdout).lines().count(), 1);
    let version = answer(&["--version"]);
    let text = version["version"].as_str().unwrap();
    assert!(text.starts_with("0.1.0 (commit "), "{text}");
    let pretty = plow(&["--version", "--pretty"]);
    assert!(String::from_utf8_lossy(&pretty.stdout).lines().count() > 1);
    assert_eq!(answer(&["--version", "--pretty"]), version);
}

#[test]
fn help_json_describes_every_command_and_every_error() {
    let help = answer(&["help", "--json"]);
    assert_eq!(help["version"], answer(&["--version"])["version"]);
    let exits: Vec<u64> = (help["exit_codes"].as_array().unwrap().iter())
        .map(|exit| exit["code"].as_u64().unwrap())
        .collect();
    assert_eq!(exits, [1, 2, 4, 5]);
    let codes = help["error_codes"].as_array().unwrap();
    assert!(codes.contains(&serde_json::json!({"code": "usage", "exit": 2})));
    assert!(codes.contains(&serde_json::json!({"code": "outcome_unknown", "exit": 5})));
    let actions = help["actions"].as_array().unwrap();
    let ids: Vec<&str> = actions.iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "help",
            "chat.list",
            "chat.read",
            "chat.send",
            "chat.create",
            "chat.download",
            "chat.react",
            "claude",
            "status",
            "install.claude",
            "uninstall.claude",
            "mcp.claude"
        ]
    );
    assert_eq!(actions[0]["examples"][0]["command"], "plow help --json");
    let one = answer(&["help", "help", "--json"]);
    assert_eq!(one["actions"][0], help["actions"][0]);
    let chat = answer(&["help", "chat", "--json"]);
    assert_eq!(chat["actions"].as_array().unwrap().len(), 6);
}

#[test]
fn help_without_json_is_the_commands_help_text() {
    let out = plow(&["help", "help"]);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Usage: plow help"));
}

#[test]
fn a_wrong_command_line_is_a_usage_error_with_exit_2() {
    for args in [
        &[][..],
        &["nope"],
        &["help", "--nope"],
        &["help", "nope", "--json"],
    ] {
        let error = error(args);
        assert_eq!(error["code"], "usage", "{args:?}");
        assert_eq!(error["exit"], 2, "{args:?}");
        let next = error["next"].as_str().unwrap();
        assert!(next.starts_with("plow help"), "{args:?}");
    }
}

#[test]
fn status_says_who_receives() {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_plow"))
        .arg("status")
        .env("PLOW_HOME", home.path())
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["receiving"], serde_json::json!([]));
    assert_eq!(status["version"], answer(&["--version"])["version"]);
}

/// A folder holding a stand-in `claude` that answers `plugin list --json`
/// with `plugins` and otherwise prints its folder and arguments, and
/// leaves its environment in the folder's `env`.
fn fake_claude(plugins: &str) -> tempfile::TempDir {
    let bin = tempfile::tempdir().unwrap();
    let script = format!(
        "#!/bin/sh\nif [ \"$*\" = 'plugin list --json' ]; then echo '{plugins}'; exit; fi\nenv > \"$(dirname \"$0\")/env\"\necho \"in $(pwd -P)\"\necho \"args $*\"\n"
    );
    let path = bin.path().join("claude");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    bin
}

const PLOW_INSTALLED: &str = r#"[{"id":"plow@plow","scope":"user"}]"#;

/// `plow claude ARGS` with a throwaway home, only `bin` before the system's
/// own programs on PATH, and no Plow or latch settings of this process's.
fn plow_claude_command(home: &std::path::Path, bin: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plow"));
    command
        .arg("claude")
        .args(args)
        .env("HOME", home)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    for name in [
        "CLAUDE_CONFIG_DIR",
        "PLOW_HOME",
        "PLOW_AGENT_TOKEN",
        "PLOW_TOKEN_FILE",
        "PLOW_API_BASE",
        "PLOW_API_URL",
        "LATCH_STATE_DIR",
    ] {
        command.env_remove(name);
    }
    command
}

fn plow_claude(home: &std::path::Path, bin: &std::path::Path, args: &[&str]) -> Output {
    plow_claude_command(home, bin, args).output().unwrap()
}

/// The environment the fake `claude` in `bin` last ran with.
fn claude_env(bin: &std::path::Path) -> std::collections::HashMap<String, String> {
    let env = std::fs::read_to_string(bin.join("env")).unwrap();
    (env.lines())
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

#[test]
fn on_a_mac_claudes_latch_is_the_agent_with_its_token() {
    let home = tempfile::tempdir().unwrap();
    let plow_home = home.path().join(".plow");
    std::fs::create_dir_all(&plow_home).unwrap();
    let agent_env = "PLOW_API_BASE=http://plow.test/\nPLOW_AGENT_TOKEN=tok_agent\n";
    std::fs::write(plow_home.join("agent.env"), agent_env).unwrap();
    let bin = fake_claude(PLOW_INSTALLED);
    let out = plow_claude(home.path(), bin.path(), &[]);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");

    let env = claude_env(bin.path());
    let latch = plow_home.join("latch");
    assert_eq!(env["LATCH_STATE_DIR"], latch.to_str().unwrap());
    assert_eq!(env["PLOW_API_BASE"], "http://plow.test");
    assert_eq!(env["PLOW_AGENT_TOKEN"], "tok_agent");
    let local_bin = home.path().join(".local/bin");
    let path: Vec<_> = std::env::split_paths(&env["PATH"]).collect();
    assert_eq!(path.last(), Some(&local_bin), "{path:?}");
}

#[test]
fn behind_a_proxy_claudes_latch_has_the_base_and_no_token() {
    let home = tempfile::tempdir().unwrap();
    let bin = fake_claude(PLOW_INSTALLED);
    let local_bin = home.path().join(".local/bin");
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        bin.path().display(),
        local_bin.display()
    );
    let out = plow_claude_command(home.path(), bin.path(), &[])
        .env("PLOW_API_BASE", "https://plow-vm.int.exe.xyz")
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");

    let env = claude_env(bin.path());
    assert_eq!(env["PLOW_API_BASE"], "https://plow-vm.int.exe.xyz");
    assert!(!env.contains_key("PLOW_AGENT_TOKEN"), "{env:?}");
    assert!(env.contains_key("LATCH_STATE_DIR"));
    // Already on PATH, so it stays where it was.
    assert_eq!(env["PATH"], path);
}

fn trusted(config: &std::path::Path, dir: &std::path::Path) -> Value {
    let config: Value = serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
    config["projects"][dir.to_str().unwrap()]["hasTrustDialogAccepted"].clone()
}

#[test]
fn plow_claude_becomes_claude_in_a_trusted_plow_folder() {
    let home = tempfile::tempdir().unwrap();
    let bin = fake_claude(PLOW_INSTALLED);
    let out = plow_claude(home.path(), bin.path(), &["--", "--continue", "hi"]);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");

    let dir = std::fs::canonicalize(home.path().join("plow")).unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(said, format!("in {}\nargs --continue hi\n", dir.display()));
    assert_eq!(trusted(&home.path().join(".claude.json"), &dir), true);
}

#[test]
fn plow_claude_brings_an_installed_plugin_up_to_this_plow() {
    let home = tempfile::tempdir().unwrap();
    let plugin = home.path().join(".plow/claude/plugin/plow");
    let deliver = plugin.join("hooks/deliver.ts");
    std::fs::create_dir_all(deliver.parent().unwrap()).unwrap();
    std::fs::write(&deliver, "// an older plow's module").unwrap();
    let bin = fake_claude(PLOW_INSTALLED);
    let out = plow_claude(home.path(), bin.path(), &[]);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");

    let built = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("claude/plow");
    for file in [
        "hooks/deliver.ts",
        "hooks/hooks.json",
        ".claude-plugin/plugin.json",
        "skills/latch/SKILL.md",
    ] {
        let on_disk = std::fs::read(plugin.join(file)).unwrap();
        assert_eq!(on_disk, std::fs::read(built.join(file)).unwrap(), "{file}");
    }
}

#[test]
fn plow_claude_trusts_a_folders_real_path_in_claudes_config_dir() {
    let home = tempfile::tempdir().unwrap();
    let bin = fake_claude(PLOW_INSTALLED);
    let real = home.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, home.path().join("link")).unwrap();
    let config_dir = home.path().join("config");
    let out = Command::new(env!("CARGO_BIN_EXE_plow"))
        .args(["claude", "link"])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
        .env("CLAUDE_CONFIG_DIR", &config_dir)
        .env_remove("PLOW_HOME")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");

    let real = std::fs::canonicalize(real).unwrap();
    assert_eq!(trusted(&config_dir.join(".claude.json"), &real), true);
    assert!(!home.path().join(".claude.json").exists());
}

#[test]
fn plow_claude_installs_plow_first_when_claude_lacks_it() {
    let home = tempfile::tempdir().unwrap();
    let bin = fake_claude("[]");
    let error = {
        let out = plow_claude(home.path(), bin.path(), &[]);
        assert!(out.stdout.is_empty(), "{out:?}");
        let line: Value = serde_json::from_slice(&out.stderr).unwrap();
        line["error"].clone()
    };
    // The test binary is a debug build, which plow install claude refuses.
    assert_eq!(error["code"], "debug_build");
    assert!(!home.path().join(".claude.json").exists());
}

#[test]
fn plow_claude_without_claude_says_so() {
    let home = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let out = plow_claude(home.path(), empty.path(), &[]);
    assert!(out.stdout.is_empty(), "{out:?}");
    let line: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["code"], "claude_not_found");
    assert_eq!(out.status.code(), Some(1));
}
