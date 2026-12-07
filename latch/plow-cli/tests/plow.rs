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
    assert_eq!(
        line["error"]["exit"],
        out.status.code().unwrap(),
        "{stderr}"
    );
    line["error"].clone()
}

#[test]
fn version_is_json_on_one_line_or_indented_with_the_same_content() {
    let compact = plow(&["--version"]);
    assert_eq!(String::from_utf8_lossy(&compact.stdout).lines().count(), 1);
    let version = answer(&["--version"]);
    assert!(
        version["version"]
            .as_str()
            .unwrap()
            .starts_with("0.1.0 (commit ")
    );
    let pretty = plow(&["--version", "--pretty"]);
    assert!(String::from_utf8_lossy(&pretty.stdout).lines().count() > 1);
    assert_eq!(answer(&["--version", "--pretty"]), version);
}

#[test]
fn help_json_describes_every_command_and_every_error() {
    let help = answer(&["help", "--json"]);
    assert_eq!(help["version"], answer(&["--version"])["version"]);
    assert_eq!(help["exit_codes"][0]["code"], 2);
    let codes = help["error_codes"].as_array().unwrap();
    assert!(
        codes
            .iter()
            .any(|code| code["code"] == "usage" && code["exit"] == 2)
    );
    let actions = help["actions"].as_array().unwrap();
    let ids: Vec<&str> = actions.iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["help"]);
    assert_eq!(actions[0]["examples"][0]["command"], "plow help --json");
    assert_eq!(
        answer(&["help", "help", "--json"])["actions"],
        help["actions"]
    );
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
        assert!(
            error["next"].as_str().unwrap().starts_with("plow help"),
            "{args:?}"
        );
    }
}
