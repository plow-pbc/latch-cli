//! Runs the real `plow` binary, to check what an agent sees: one JSON object
//! on stdout, or one JSON error line on stderr whose `exit` is the process's.

use std::process::{Command, Output};

use serde_json::{Value, json};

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
    assert!(text.ends_with(", local build)"), "{text}");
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
            "setup",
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

/// A person reading `plow setup --help` learns what Enter at the handoff does.
#[test]
fn setup_help_says_what_enter_does() {
    let out = plow(&["setup", "--help"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    for said in ["press Enter", "kitchen attach sous"] {
        assert!(text.contains(said), "{said:?} not in: {text}");
    }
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

    let ours = include_bytes!("../claude/plow/hooks/deliver.ts");
    let on_disk = std::fs::read(&deliver).unwrap();
    assert!(on_disk == ours, "deliver.ts is not this plow's: {out:?}");
}

#[test]
fn install_files_only_writes_the_plugin_and_runs_no_claude() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    // The home as given, and the plugin_dir it must come out as: whole,
    // for a harness that starts Claude Code from another folder.
    let absolute = dir.join("home");
    for (home, plugin) in [
        (absolute.clone(), absolute.join("claude/plugin/plow")),
        ("agent".into(), dir.join("agent/claude/plugin/plow")),
    ] {
        // No `claude` on PATH: nothing is registered with Claude Code.
        let out = Command::new(env!("CARGO_BIN_EXE_plow"))
            .args(["install", "claude", "--files-only"])
            .env("PLOW_HOME", &home)
            .env("PATH", &dir)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let done: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(done["plugin_dir"], serde_json::json!(plugin));
        let manifest = std::fs::read(plugin.join(".claude-plugin/plugin.json")).unwrap();
        let ours = include_bytes!("../claude/plow/.claude-plugin/plugin.json");
        assert!(manifest == ours);
    }
}

// An agent made in a folder other than by setup: the folder gets setup's
// settings and plow's plugin in its own .plow, whatever PLOW_HOME is, and
// its first session there starts from a kept record, so what was said to
// it before is delivered. Asked first with --check, it writes nothing, and
// refuses a setup unfinished there, which is setup's to finish.
// Settings that aren't a JSON object are refused, never replaced. A folder
// with no credential, a team without a line, is set up as cooks are: no
// plow, and a latch of its own with no login.
#[test]
fn install_files_only_for_a_new_agents_folder_keeps_its_record_for_the_first_session() {
    let dir = test_dir();
    let home = dir.path().join("team/.plow");
    std::fs::create_dir_all(&home).unwrap();
    let env = "PLOW_AGENT_TOKEN=t\nPLOW_API_BASE=https://plow.example\n# plow-agent-uid: agt_1\n";
    std::fs::write(home.join("agent.env"), env).unwrap();
    let install = |more: &[&str]| prepare_team(dir.path(), "team", more);
    let settings = home.join("../.kitchen.json");
    assert!(install(&["--check"]).status.success() && !settings.exists());
    std::fs::write(home.join("setup.json"), "{}").unwrap();
    assert!(!install(&["--check"]).status.success());
    let out = install(&[]);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let kept = std::fs::read_dir(home.join("claude/receive")).unwrap();
    assert_eq!(kept.count(), 1, "{out:?}");
    assert!(home.join("setup.json").exists());
    let installed: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    assert_eq!(
        installed["sous"]["claude"]["pluginDirs"][0],
        serde_json::json!(home.join("claude/plugin/plow"))
    );
    std::fs::write(&settings, "[1]").unwrap();
    assert!(!install(&[]).status.success());
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "[1]");

    // A folder switched between no line and an agent keeps none of the other
    // mode's entries, pins latch to each one's state, and keeps the person's.
    let plugin = json!(home.join("claude/plugin/plow"));
    let denial = json!([{"serverName": "plow"}]);
    let mine = json!({"enabledPlugins": {"plow@plow": false}, "deniedMcpServers": denial});
    let on = json!({"enabledPlugins": {"plow@plow": true}});
    for mut set in [json!({}), mine, on] {
        let owned = set.clone();
        set["env"] = json!({"KEEP": "1"});
        let kept = json!({"sous": {"claude": {"settings": set}}});
        std::fs::write(&settings, kept.to_string()).unwrap();
        for agent in [true, false, true, false] {
            match agent {
                true => std::fs::write(home.join("agent.env"), env).unwrap(),
                false => std::fs::remove_file(home.join("agent.env")).unwrap(),
            }
            let out = install(&[]);
            assert!(out.status.success(), "{out:?}");
            let installed: Value =
                serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
            let set = &installed["sous"]["claude"]["settings"];
            let got = [
                json!(
                    installed["sous"]["claude"]["pluginDirs"]
                        .as_array()
                        .is_some_and(|d| d.contains(&plugin))
                ),
                set["env"]["LATCH_STATE_DIR"].clone(),
                set["enabledPlugins"]["plow@plow"].clone(),
                json!(set["deniedMcpServers"] == denial),
                set["env"]["KEEP"].clone(),
            ];
            let want = [
                json!(agent),
                json!(home.join(if agent { "latch" } else { "cooks/latch" })),
                agent
                    .then(|| owned["enabledPlugins"]["plow@plow"].clone())
                    .unwrap_or(json!(false)),
                json!(!agent || owned["deniedMcpServers"] == denial),
                json!("1"),
            ];
            assert_eq!(got, want, "{installed}");
        }
    }
    // A link to a credential that's gone is refused, never taken for no line.
    std::os::unix::fs::symlink(dir.path().join("gone"), home.join("agent.env")).unwrap();
    let out = install(&[]);
    let said = String::from_utf8_lossy(&out.stderr).contains("can't read credential");
    assert!(!out.status.success() && said, "{out:?}");
}

/// A link at a team's latch folder or where plow writes, on the way there or
/// right inside, or to a credential for its cooks, is
/// refused before anything is written, and left as it is.
#[test]
fn a_team_folder_uses_only_the_latch_folders_made_for_it() {
    let dir = test_dir();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let links = ".plow .plow/latch .plow/latch/key .plow/cooks .plow/cooks/latch \
        .plow/cooks/latch/key .plow/cooks/agent.env .plow/files .plow/files/any.png .plow/claude \
        .plow/claude/receive .plow/claude/receive/any.lock .plow/claude/plugin \
        .plow/claude/plugin/plow/hooks .plow/claude/plugin/plow/skills/latch";
    for (i, link) in links.split_whitespace().enumerate() {
        let team = dir.path().join(format!("team{i}"));
        let link = team.join(link);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        let folder = team.to_str().unwrap();
        for out in [
            prepare_team(dir.path(), folder, &["--check"]),
            prepare_team(dir.path(), folder, &[]),
            plow(&["check-latch", "--team", folder]),
        ] {
            let said = String::from_utf8_lossy(&out.stderr).contains(link.to_str().unwrap());
            assert!(!out.status.success() && said, "{link:?} {out:?}");
        }
        assert!(link.is_symlink() && !team.join(".kitchen.json").exists());
    }
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);

    let home = dir.path().join("made/.plow");
    std::fs::create_dir_all(home.join("latch/plugins")).unwrap();
    std::fs::write(home.join("latch/config.json"), "{}").unwrap();
    std::fs::create_dir_all(home.join("cooks")).unwrap();
    assert!(prepare_team(dir.path(), "made", &[]).status.success());
    // An unfinished setup there doesn't stop the team starting.
    std::fs::write(home.join("setup.json"), "{}").unwrap();
    let made = home.parent().unwrap().to_str().unwrap();
    assert!(plow(&["check-latch", "--team", made]).status.success());
    // One that can't be read is named.
    std::fs::write(home.join("cooks/latch"), "").unwrap();
    let out = prepare_team(dir.path(), "made", &["--check"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("made/.plow/cooks/latch"));
}

/// So are the ones under the PLOW_HOME a session starts plow with, which
/// may itself be a link.
#[test]
fn a_plow_home_with_a_linked_latch_folder_is_refused() {
    let home = test_dir();
    let linked = home.path().join("linked");
    std::os::unix::fs::symlink(home.path(), &linked).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_plow"))
            .args(args)
            .env("PLOW_HOME", &linked)
            .env("PLOW_CHAT_SOURCE", format!("dir:{}", linked.display()))
            .env("PLOW_RECEIVE", "off")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let commands = [
        &["install", "claude", "--files-only"][..],
        &["mcp", "claude"],
        &["check-latch", linked.to_str().unwrap()],
    ];
    for args in commands {
        assert!(run(args).status.success(), "{args:?}");
    }
    // One can turn into a link after the folder was set up.
    std::os::unix::fs::symlink("gone", home.path().join("latch")).unwrap();
    for args in commands {
        let out = run(args);
        let said = String::from_utf8_lossy(&out.stderr).contains("linked/latch is a link");
        assert!(!out.status.success() && said, "{out:?}");
    }
}

/// A throwaway folder in the repo's gitignored `.dev/`.
fn test_dir() -> tempfile::TempDir {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev/tests");
    std::fs::create_dir_all(&tests).unwrap();
    tempfile::tempdir_in(tests.canonicalize().unwrap()).unwrap()
}

/// plow prepares the team in `folder` of `home`.
fn prepare_team(home: &std::path::Path, folder: &str, more: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_plow"))
        .args(["install", "claude", "--files-only", "--new-agent-folder"])
        .arg(folder)
        .args(more)
        .current_dir(home)
        .env_remove("PLOW_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("HOME", home)
        .env("PATH", home)
        .output()
        .unwrap()
}

// A new team meets Claude Code's first-run questions answered, as plow
// setup's agent does, keeping what the person chose. Its folder can hold
// someone else's files, so it's never trusted, wherever it is. A config
// that can't be changed is left alone.
#[test]
fn a_new_team_has_claudes_first_run_answered() {
    let dir = test_dir();
    let config = dir.path().join(".claude.json");
    let prepare = |folder: &str, more: &[&str]| {
        std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        let out = prepare_team(dir.path(), folder, more);
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    };
    let read = || std::fs::read_to_string(&config).unwrap();
    let parsed = || serde_json::from_str::<Value>(&read()).unwrap();
    prepare("code/ada", &["--check"]);
    assert!(!config.exists());
    prepare("code/ada", &[]);
    assert_eq!(
        parsed(),
        json!({"hasCompletedOnboarding": true, "theme": "dark"})
    );
    std::fs::write(&config, r#"{"theme": "light"}"#).unwrap();
    prepare("Plow/agents/ada", &[]);
    assert_eq!(
        parsed(),
        json!({"hasCompletedOnboarding": true, "theme": "light"})
    );
    // Answered already, it isn't written again.
    let compact = parsed().to_string();
    std::fs::write(&config, &compact).unwrap();
    prepare("Plow/agents/ada", &[]);
    assert_eq!(read(), compact);
    std::fs::write(&config, "{oops").unwrap();
    prepare("Plow/agents/cy", &[]);
    assert_eq!(read(), "{oops");
}
