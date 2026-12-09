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

#[test]
fn the_mcp_server_brings_the_installed_plugin_up_to_this_plow() {
    let home = tempfile::tempdir().unwrap();
    let plugin = home.path().join("claude/plugin/plow");
    let deliver = plugin.join("hooks/deliver.ts");
    std::fs::create_dir_all(deliver.parent().unwrap()).unwrap();
    std::fs::write(&deliver, "// an older plow's module").unwrap();
    // Claude Code starts it with stdin piped; here stdin ends at once.
    let out = Command::new(env!("CARGO_BIN_EXE_plow"))
        .args(["mcp", "claude"])
        .env("PLOW_HOME", home.path())
        .env("PLOW_CHAT_SOURCE", format!("dir:{}", home.path().display()))
        .env("PLOW_RECEIVE", "off")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");

    let built = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("claude/plow");
    for file in [
        "hooks/deliver.ts",
        "hooks/hooks.json",
        ".claude-plugin/plugin.json",
        "hooks/latch.ts",
        "skills/latch/SKILL.md",
    ] {
        let on_disk = std::fs::read(plugin.join(file)).ok();
        let ours = std::fs::read(built.join(file)).ok();
        assert!(on_disk == ours, "{file} is not this plow's: {out:?}");
    }
}
