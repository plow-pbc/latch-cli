//! `plow setup` in a throwaway home, with stand-ins for each installer and
//! program it runs, each of which notes its arguments in `$HOME/calls`.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

use sha2::Digest;

/// Every program setup finds or installs: it notes the call, says
/// `$0.version`, takes `$0.newer` as its update (or prints `$0.answer`, or
/// that it updated nothing; it fails while `$FAKES/update-fails` exists),
/// and signs Claude in, unless `$FAKES/no-login` exists; its requests
/// fail while `ANTHROPIC_API_KEY` is set. While `$FAKES/killed` exists its
/// latch stops as it makes an agent, its temporary file left behind; while
/// `$FAKES/line-held` does, no number is free. As latch it is signed in to Plow, has one free number, Elm's, and makes agents
/// whose greeting is sent; as latch or kitchen it starts and attaches, noting
/// the folder, failing to while `$FAKES/no-tty` exists. As kitchen it can
/// start without waiting for the sous, unless `$FAKES/old-kitchen` exists;
/// while `$FAKES/first-run` exists (Claude on its first-run screens), a
/// start that waits times out. A call
/// whose environment holds the shell's secret is noted as holding it.
const FAKE: &str = r#"#!/bin/sh
echo "${0##*/} $*${LATCH_STATE_DIR:+ in $LATCH_STATE_DIR}${PLOW_API_BASE:+ at $PLOW_API_BASE}${PLOW_API_URL:+ at $PLOW_API_URL}${A_SHELL_SECRET:+ holding a secret}${LATCH_APPLICATIONS:+ apps in $LATCH_APPLICATIONS}${LATCH_NO_UPDATE_CHECK:+ unchecked}" >> "$HOME/calls"
case "$1 $2" in
  --version*) cat "$0.version" ;;
  update*)
    if [ -e "$FAKES/update-fails" ]; then echo 'update failed' >&2; exit 1
    elif [ -e "$0.newer" ]; then mv "$0.newer" "$0.version"; echo '{"updated":true}'
    elif [ -e "$0.answer" ]; then cat "$0.answer"
    else echo '{"updated":false}'
    fi ;;
  auth*) [ ! -e "$FAKES/no-login" ] || exit 1
    [ "$2" = status ] || { echo 'opening your browser' >&2; : > "$HOME/signed-in"; }; [ -e "$HOME/signed-in" ] ;;
  -p*) [ -z "${ANTHROPIC_API_KEY:-}" ] ;;
  "status --local") echo '{"login":{"kind":"device"},"this_machine":{"name":"mac"}}' ;;
  "agents lines") [ -e "$FAKES/line-held" ] && free=false || free=true
    echo '{"lines":[{"uid":"ln_1","number":"+15550000001","name":"Elm","available":'$free'}]}' ;;
  "agents new")
    for arg; do case "$arg" in --name=*) name=${arg#--name=} ;; esac; done
    while [ "$1" != --credential-file ]; do shift; done
    mkdir -p "${2%/*}"
    if [ -e "${2%/*}/.agent.env.latch-new" ]; then echo '{"error":{"code":"credential_file_exists"}}' >&2; exit 2; fi
    if [ -e "$FAKES/killed" ]; then : > "${2%/*}/.agent.env.latch-new"; exit 1; fi
    printf 'PLOW_AGENT_TOKEN=secret
# plow-agent-uid: u1
' > "$2"
    echo "$name" > "$HOME/agent-name"
    echo "{\"agent\":{\"name\":\"$name\",\"line\":{\"number\":\"+15550000001\"}},\"greeting\":\"sent\"}" ;;
  "agents show") echo '{"agent":{"name":"'"$(cat "$HOME/agent-name")"'","line":{"number":"+15550000001"}}}' ;;
  "open --help") [ -e "$FAKES/old-kitchen" ] || echo '      --no-wait  With --detach, return once the sous starts' ;;
  "open --detach") [ "$3" != --no-wait ] && [ -e "$FAKES/first-run" ] && { echo '{"error":{"message":"timed out"}}' >&2; exit 1; }; echo '{}' ;;
  "serve -d") echo '{}' ;;
  "attach ") echo "attached in $PWD" >> "$HOME/calls"; [ ! -e "$FAKES/no-tty" ] || { echo 'open terminal failed: not a terminal' >&2; exit 1; } ;;
esac
"#;

/// curl: latch's and kitchen's release files from `$FAKES/<host>/<path>`,
/// and with `-o FILE` Claude's installer, which installs it at 1.0. With
/// `$FAKES/cut`, that download breaks off after a first line that would run,
/// and curl names a proxy with its password.
const CURL: &str = r#"#!/bin/sh
echo "curl $*" >> "$HOME/calls"
case "$2" in https://claude.ai/*) ;; *) exec cat "$FAKES/${2#https://}" ;; esac
if [ -e "$FAKES/cut" ]; then echo ': > ~/ran' > "$4"; echo 'curl: proxy http://me:pw@proxy' >&2; exit 18; fi
echo "mkdir -p ~/.local/bin; cp '$FAKES/fake' ~/.local/bin/claude; echo 'claude 1.0' > ~/.local/bin/claude.version" > "$4"
"#;

/// Homebrew, as chatty as the real one.
const BREW: &str = r#"#!/bin/sh
echo "brew $*" >> "$HOME/calls"
echo "==> Pouring tmux bottle"; echo "Warning: brew noise" >&2
cp "$FAKES/fake" "$FAKES/$2"
"#;

/// A release's install.sh: it installs `program` at 1.0.
fn install_sh(program: &str) -> String {
    format!(
        "echo \"{program} install.sh $*${{A_SHELL_SECRET:+ holding a secret}}${{LATCH_APPLICATIONS:+ apps in $LATCH_APPLICATIONS}}${{LATCH_NO_UPDATE_CHECK:+ unchecked}}\" >> \"$HOME/calls\"
mkdir -p ~/.local/bin; cp \"$(command -v fake)\" ~/.local/bin/{program}; echo '{program} 1.0' > ~/.local/bin/{program}.version
"
    )
}

const TAG: &str = "v0.1.0-1";

struct Mac {
    home: tempfile::TempDir,
    fakes: tempfile::TempDir,
    key: minisign::KeyPair,
}

impl Mac {
    /// A Mac with nothing of setup's yet: only the system's own tools, and
    /// Homebrew if `brew`.
    fn new(brew: bool) -> Mac {
        let mac = Mac {
            home: tempfile::tempdir().unwrap(),
            fakes: tempfile::tempdir().unwrap(),
            key: minisign::KeyPair::generate_unencrypted_keypair().unwrap(),
        };
        for program in ["latch", "kitchen"] {
            mac.release(
                program,
                &install_sh(program),
                &install_sh(program),
                &mac.key,
            );
        }
        mac.write("fake", FAKE);
        mac.write("curl", CURL);
        if brew {
            mac.write("brew", BREW);
        }
        for tool in ["bash", "cat", "cp", "mkdir", "mv", "sh"] {
            let system = ["/bin", "/usr/bin"].map(|dir| Path::new(dir).join(tool));
            let found = system.iter().find(|path| path.exists()).unwrap();
            symlink(found, mac.fakes.path().join(tool)).unwrap();
        }
        mac
    }

    /// `program`'s newest release, where setup looks for it, serving
    /// `script` as its install.sh, with a SHA256SUMS that lists `listed`'s
    /// hash, signed by `signer`.
    fn release(&self, program: &str, script: &str, listed: &str, signer: &minisign::KeyPair) {
        let sign = |bytes: &[u8]| {
            let comment = format!("{program} {TAG}");
            let signature = minisign::sign(None, &signer.sk, bytes, Some(&comment), None);
            signature.unwrap().to_string()
        };
        let (base, latest_path, folder) = match program {
            "latch" => ("releases.plow.co/latch-cli", "latest.json", "releases"),
            _ => (
                "github.com/plow-pbc/kitchen/releases",
                "latest/download/latest.json",
                "download",
            ),
        };
        let base = self.fakes.path().join(base);
        let release = base.join(format!("{folder}/{TAG}"));
        std::fs::create_dir_all(&release).unwrap();
        std::fs::create_dir_all(base.join(latest_path).parent().unwrap()).unwrap();
        let latest = format!(r#"{{"tag":"{TAG}","build":1}}"#);
        let hash = sha2::Sha256::digest(listed.as_bytes());
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        let sums = format!("{hash}  install.sh\n");
        for (file, bytes) in [
            (base.join(latest_path), latest.as_bytes()),
            (release.join("SHA256SUMS"), sums.as_bytes()),
        ] {
            std::fs::write(&file, bytes).unwrap();
            let mut signature = file.into_os_string();
            signature.push(".minisig");
            std::fs::write(signature, sign(bytes)).unwrap();
        }
        std::fs::write(release.join("install.sh"), script).unwrap();
    }

    fn write(&self, name: &str, script: &str) {
        let path = self.fakes.path().join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// Setup answering its questions with Enter: yes to installing, the
    /// default name, the preselected number or yes to a folder already
    /// there, and Enter to open the agent.
    fn setup(&self) -> Output {
        self.answering("\n\n\n\n")
    }

    fn answering(&self, input: &str) -> Output {
        self.answer(&mut self.command(), input)
    }

    fn answer(&self, setup: &mut Command, input: &str) -> Output {
        setup.stdin(std::process::Stdio::piped());
        setup.stdout(std::process::Stdio::piped());
        setup.stderr(std::process::Stdio::piped());
        let mut child = setup.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // Setup may stop before it reads its answers; what it did is in its
        // output, and an answer it never read is not the test's failure.
        if let Err(err) = std::io::Write::write_all(&mut stdin, input.as_bytes()) {
            assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe, "{err}");
        }
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    fn command(&self) -> Command {
        let _ = std::fs::remove_file(self.home.path().join("calls"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_plow"));
        command
            .arg("setup")
            .env("HOME", self.home.path())
            .env("PATH", self.fakes.path())
            .env("FAKES", self.fakes.path())
            .env("PLOW_TEST_RELEASE_KEY", self.key.pk.to_base64())
            .env("A_SHELL_SECRET", "hunter2")
            .env("LATCH_APPLICATIONS", "/Apps")
            .env("LATCH_NO_UPDATE_CHECK", "1")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN");
        command
    }

    /// Setup given `folder` and `flags`, and nothing to read an answer from.
    fn flagged(&self, folder: &Path, flags: &str) -> Output {
        let mut setup = self.command();
        setup.arg(format!("--folder={}", folder.display()));
        setup.args(flags.split(' '));
        self.answer(&mut setup, "")
    }

    /// Claude Code's config, as setup left it.
    fn claude_config(&self) -> serde_json::Value {
        let config = std::fs::read(self.home.path().join(".claude.json")).unwrap();
        serde_json::from_slice(&config).unwrap()
    }

    /// Where setup keeps the creates it hasn't finished.
    fn unfinished(&self) -> std::path::PathBuf {
        let private = self.home.path().join("Library/Application Support/Plow");
        private.join("unfinished-setups")
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.home.path().join("calls")).unwrap_or_default()
    }

    fn log(&self) -> String {
        let log = self.home.path().join("Library/Logs/Plow/setup.log");
        std::fs::read_to_string(log).unwrap_or_default()
    }
}

fn said(out: &Output) -> String {
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn answers_a_program_exits_without_reading_are_not_an_error() {
    let mac = Mac::new(true);
    // More than a pipe holds, so the write is still under way when `true`
    // exits and its end of the pipe closes.
    let out = mac.answer(&mut Command::new("/usr/bin/true"), &"\n".repeat(1 << 20));
    assert!(out.status.success());
}

#[test]
fn a_log_that_leads_elsewhere_is_not_followed() {
    let mac = Mac::new(true);
    let logs = mac.home.path().join("Library/Logs/Plow");
    std::fs::create_dir_all(&logs).unwrap();
    let other = mac.home.path().join("other");
    std::fs::write(&other, "theirs").unwrap();
    std::fs::set_permissions(&other, PermissionsExt::from_mode(0o644)).unwrap();
    symlink(&other, logs.join("setup.log")).unwrap();
    let out = mac.setup();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = line["error"]["message"].as_str().unwrap();
    assert!(message.starts_with("Can't write"), "{line}");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "theirs");
    let mode = std::fs::metadata(&other).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
    assert!(mac.calls().is_empty(), "{}", mac.calls());
}

#[test]
fn setup_installs_what_is_missing_then_only_updates_through_each_tools_updater() {
    let mac = Mac::new(true);
    let out = mac.setup();
    let first = said(&out);
    assert!(first.starts_with("   ▄▄▄██▄▄ "), "the logo first: {first}");
    for line in [
        "  ✓ Nothing set up yet",
        "    • computer use (latch): lets your agent use this Mac",
        "    • agent harness (kitchen): starts your agent and keeps it going",
        "  Install them now? [Y/n] ",
        "  ✓ computer use (latch) 1.0\n",
        "  ✓ agent harness (kitchen) 1.0\n",
    ] {
        assert!(first.contains(line), "{first}");
    }
    // tmux comes with kitchen, on its line.
    assert!(
        !first.contains("tmux") && first.matches("(kitchen) 1.0").count() == 1,
        "{first}"
    );
    // What installers print is kept in the log, off the screen.
    assert!(
        !first.contains("brew noise") && !first.contains("Pouring"),
        "{first}"
    );
    let log = mac.log();
    assert!(
        log.contains("==> Pouring tmux bottle") && log.contains("Warning: brew noise"),
        "{log}"
    );
    // Only the person reads the log, one left readable before too.
    let log = mac.home.path().join("Library/Logs/Plow/setup.log");
    std::fs::set_permissions(&log, PermissionsExt::from_mode(0o644)).unwrap();
    let calls = mac.calls();
    assert!(calls.contains("brew install tmux"), "{calls}");
    assert!(
        calls.contains("curl -fsSL https://claude.ai/install.sh"),
        "{calls}"
    );
    assert!(calls.contains("claude auth login"), "{calls}");
    assert!(
        calls.contains(&format!(
            "latch install.sh {TAG} --non-interactive apps in /Apps unchecked"
        )),
        "{calls}"
    );

    // A latch newer than any release, which only an installer could take back.
    let bin = mac.home.path().join(".local/bin");
    std::fs::write(bin.join("latch.version"), "latch 9.0").unwrap();
    // A same-build repair, which stopped the host running in a terminal.
    let answer =
        r#"{"updated":true,"repaired":["gog"],"host":{"running":false,"next":"latch serve"}}"#;
    std::fs::write(bin.join("latch.answer"), answer).unwrap();
    std::fs::write(bin.join("kitchen.newer"), "kitchen 1.1").unwrap();
    let again = said(&mac.setup());
    for line in [
        "  ✓ 3 of 3 tools already here",
        "  ✓ computer use (latch) 9.0 · already installed",
        "  ✓ computer use (latch) 9.0 · repaired",
        "  ✓ agent harness (kitchen) updated from kitchen 1.0 to kitchen 1.1",
        "  ✓ Claude is ready",
    ] {
        assert!(again.contains(line), "{again}");
    }
    assert!(!again.contains("Install them now?"), "{again}");
    assert!(mac.log().contains("latch: its host stopped for the update"));
    let mode = std::fs::metadata(&log).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let calls = mac.calls();
    assert!(
        calls.contains("latch update") && calls.contains("kitchen update"),
        "{calls}"
    );
    // The stopped host starts again straight after latch's update.
    let restart = calls.find("latch serve -d --again").unwrap();
    assert!(restart < calls.find("kitchen update").unwrap(), "{calls}");
    // A host's launchd job keeps the environment it starts in, whether latch's
    // update or setup starts it: none of the shell's secrets.
    let latch = |call: &&str| call.starts_with("latch update") || call.starts_with("latch serve");
    assert!(
        (calls.lines().filter(latch))
            .all(|call| !call.contains("secret") && call.ends_with("apps in /Apps unchecked")),
        "{calls}"
    );
    assert!(calls.contains("kitchen update holding a secret"), "{calls}");
    for installs in ["curl", "brew", "auth login"] {
        assert!(!calls.contains(installs), "{calls}");
    }

    // Without tmux, the agent harness is listed and gets it, kitchen as it was.
    std::fs::remove_file(mac.fakes.path().join("tmux")).unwrap();
    // One more answer: the list's own question.
    let harness = said(&mac.answering("\n\n\n\n\n"));
    for line in [
        "  ✓ 2 of 3 tools already here",
        "    • agent harness (kitchen): starts your agent and keeps it going",
        "  ✓ agent harness (kitchen) 1.1\n",
    ] {
        assert!(harness.contains(line), "{harness}");
    }
    let calls = mac.calls();
    assert!(calls.contains("brew install tmux"), "{calls}");
    assert!(!calls.contains("kitchen install.sh"), "{calls}");

    // tmux from pixi, off PATH, is found where kitchen finds it.
    let pixi = mac.home.path().join(".pixi/bin");
    std::fs::create_dir_all(&pixi).unwrap();
    std::fs::rename(mac.fakes.path().join("tmux"), pixi.join("tmux")).unwrap();
    let found = said(&mac.setup());
    assert!(found.contains("  ✓ 3 of 3 tools already here"), "{found}");
    assert!(!mac.calls().contains("brew"), "{}", mac.calls());
}

#[test]
fn latch_and_kitchen_install_only_as_their_signed_release_lists_them() {
    let foreign = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let other_key = Mac::new(true);
    other_key.release(
        "latch",
        &install_sh("latch"),
        &install_sh("latch"),
        &foreign,
    );
    let tampered = Mac::new(true);
    tampered.release("latch", &install_sh("latch"), "another", &tampered.key);
    let kitchen = Mac::new(true);
    kitchen.release("kitchen", &install_sh("kitchen"), "another", &kitchen.key);
    for (mac, program, why) in [
        (
            other_key,
            "latch",
            "latest.json is not signed with the release key",
        ),
        (
            tampered,
            "latch",
            "its install.sh is not the one v0.1.0-1's SHA256SUMS lists",
        ),
        (
            kitchen,
            "kitchen",
            "its install.sh is not the one v0.1.0-1's SHA256SUMS lists",
        ),
    ] {
        let out = mac.setup();
        let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(line["error"]["code"], "bad_signature", "{line}");
        let message = line["error"]["message"].as_str().unwrap();
        assert!(message.contains(why) && message.contains(program), "{line}");
        assert!(!mac.home.path().join(".local/bin").join(program).exists());
    }
}

#[test]
fn an_installer_that_did_not_all_arrive_never_runs() {
    let mac = Mac::new(true);
    mac.write("cut", "");
    let out = mac.setup();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["message"], "Claude Code didn't install.");
    assert!(!mac.home.path().join("ran").exists());
    assert!(!mac.log().contains("me:pw"), "{}", mac.log());
}

#[test]
fn setup_without_tmux_or_homebrew_stops_with_the_fix() {
    let mac = Mac::new(false);
    let out = mac.setup();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["code"], "needs_setup");
    assert!(
        line["error"]["next"]
            .as_str()
            .unwrap()
            .contains("https://brew.sh")
    );
    assert_eq!(mac.calls(), "");
}

#[test]
fn a_key_that_overrides_claudes_login_is_named_not_logged_in_again() {
    let mac = Mac::new(true);
    said(&mac.setup());
    let out = mac
        .command()
        .env("ANTHROPIC_API_KEY", "stale")
        .output()
        .unwrap();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["code"], "needs_setup");
    let next = line["error"]["next"].as_str().unwrap();
    let plow = env!("CARGO_BIN_EXE_plow");
    assert_eq!(
        next,
        format!("unset ANTHROPIC_API_KEY, then run '{plow}' setup")
    );
    assert!(!mac.calls().contains("auth login"), "{}", mac.calls());
}

#[test]
fn an_update_that_fails_leaves_setup_unfinished_after_the_rest() {
    let mac = Mac::new(true);
    said(&mac.setup());
    mac.write("update-fails", "");
    let out = mac.setup();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = line["error"]["message"].as_str().unwrap();
    assert!(message.contains("`kitchen update` didn't work"), "{line}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Done."));
    let calls = mac.calls();
    assert!(calls.contains("claude auth status"), "{calls}");
    assert!(
        calls.contains("kitchen open --detach --no-wait --resume"),
        "{calls}"
    );
    // Still opened, so the person can answer Claude's first-run screens.
    assert!(calls.contains("kitchen attach"), "{calls}");
}

#[test]
fn only_a_yes_installs_what_is_missing() {
    let mac = Mac::new(true);
    // Nor spaces with no Enter after them.
    for input in ["cancel\n", "  "] {
        let out = mac.answering(input);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains("Nothing was installed."),
            "{out:?}"
        );
        let calls = mac.calls();
        assert!(!calls.contains("install"), "{calls}");
    }
}

#[test]
fn setup_signs_in_makes_the_agent_and_starts_it_and_a_rerun_keeps_it() {
    let mac = Mac::new(true);
    // Run from an agent's session: latch still acts for the owner.
    let mut in_session = mac.command();
    in_session.env("LATCH_STATE_DIR", mac.home.path().join("session"));
    in_session.env("PLOW_API_BASE", "https://session.example");
    in_session.env("PLOW_API_URL", "https://session.example");
    // Claude has never run: its first-run screens hold the sous until the
    // person answers them, attached.
    mac.write("first-run", "");
    let first = said(&mac.answer(&mut in_session, "\n\nRobin\n\n"));
    // The number first, its persona's name the default; an agent named
    // otherwise has a card under its own name, so nothing more is said.
    let picked = first.find("* 1) Elm  +15550000001\n").expect(&first);
    let named = first.find("Name your agent [Elm]: ").expect(&first);
    assert!(picked < named, "{first}");
    assert!(!first.contains("goes by"), "{first}");
    let back = "cd ~/Plow/agents/robin && ~/.local/bin/kitchen attach";
    let handoff = first
        .find("Press Enter to launch Robin's kitchen")
        .expect(&first);
    for (line, after) in [
        (
            "• Robin gets +15550000001 and sends you a quick hello.",
            false,
        ),
        (&format!("To drop back in: {back}"), false),
        ("  ✓ Robin texted you\n", true),
        ("  Opening Robin…\n", true),
    ] {
        let at = first.find(line).expect(&first);
        assert_eq!(at > handoff, after, "{line}: {first}");
    }
    let ending = format!(
        "  ✓ Robin's kitchen is still running in the background.
  Text Robin at +15550000001 anytime.
  To drop back in: {back}
"
    );
    assert!(first.ends_with(&ending), "{first}");
    let folder = mac.home.path().join("Plow/agents/robin");
    assert!(folder.join(".plow/agent.env").is_file());
    assert!(folder.join(".kitchen.json").is_file());
    // The agent's Claude Code meets none of its first-run questions.
    let claude = |config: &Path| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(config.join(".claude.json")).unwrap()).unwrap()
    };
    let config = claude(mac.home.path());
    let real = folder.canonicalize().unwrap();
    assert_eq!(config["hasCompletedOnboarding"], true);
    assert_eq!(config["theme"], "dark");
    assert_eq!(
        config["projects"][real.to_str().unwrap()]["hasTrustDialogAccepted"],
        true
    );
    let calls = mac.calls();
    for call in [
        "latch status --local",
        "latch agents new --own --credential-file",
        "--name=Robin --line ln_1",
        "kitchen open --detach --no-wait --resume",
        "latch serve -d --again",
        "kitchen attach",
    ] {
        assert!(calls.contains(call), "{call}: {calls}");
    }
    // Attached last, from the agent's folder.
    assert!(calls.trim_end().ends_with("Plow/agents/robin"), "{calls}");
    let latch = calls.lines().filter(|call| call.starts_with("latch "));
    assert!(
        latch.clone().all(|call| !call.contains("session")),
        "{calls}"
    );
    assert!(latch.count() > 4, "{calls}");

    // The same name: the agent is kept, nothing new is made.
    let again = said(&mac.answering("\nRobin\ny\n\n"));
    assert!(
        again.contains("• Robin is already set up on +15550000001."),
        "{again}"
    );
    assert!(!mac.calls().contains("agents new"), "{}", mac.calls());

    // A new name: a second agent, in its own folder, in the Claude Code
    // config $CLAUDE_CONFIG_DIR names.
    let config_dir = mac.home.path().join("claude config");
    let mut wren = mac.command();
    said(&mac.answer(wren.env("CLAUDE_CONFIG_DIR", &config_dir), "\nWren\n\n"));
    assert!(mac.calls().contains("--name=Wren"), "{}", mac.calls());
    let second = mac.home.path().join("Plow/agents/wren");
    assert!(second.join(".plow/agent.env").is_file() && second.join(".kitchen.json").is_file());
    let real = second.canonicalize().unwrap();
    let trusted = &claude(&config_dir)["projects"][real.to_str().unwrap()];
    assert_eq!(trusted["hasTrustDialogAccepted"], true);
}

// Claude Code asks about it itself: the yes to using it is not one to
// trusting it.
#[test]
fn a_folder_that_was_there_before_setup_is_not_trusted() {
    let mac = Mac::new(true);
    let robin = mac.home.path().join("Plow/agents/robin");
    std::fs::create_dir_all(robin.join(".git")).unwrap();
    std::fs::create_dir_all(robin.join(".plow")).unwrap();
    std::fs::write(robin.join(".plow/setup.lock"), "").unwrap();
    said(&mac.answering("\n\nRobin\ny\n\n"));
    let answered = serde_json::json!({"hasCompletedOnboarding": true, "theme": "dark"});
    assert_eq!(mac.claude_config(), answered);
    // Nor when --folder names it and --yes goes on without asking.
    said(&mac.flagged(&robin, "--line ln_1 --yes"));
    assert_eq!(mac.claude_config(), answered);
}

#[test]
fn anything_but_enter_at_the_handoff_makes_nothing() {
    for handoff in ["no\n", " "] {
        let mac = Mac::new(true);
        let out = mac.answering(&format!("\n\nRobin\n{handoff}"));
        assert!(!out.status.success(), "{handoff:?}");
        let calls = mac.calls();
        for call in ["agents new", "kitchen open", "attach"] {
            assert!(!calls.contains(call), "{handoff:?} {call}: {calls}");
        }
        assert!(!mac.unfinished().exists(), "{handoff:?}");
    }
}

#[test]
fn nothing_texts_before_enter_and_an_agent_that_cant_start_is_not_attached() {
    let mac = Mac::new(true);
    // The input ends at "Press Enter": no agent is made, nothing texts.
    let out = mac.answering("\n\nRobin\n");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Press Enter to launch Robin's kitchen"));
    let calls = mac.calls();
    assert!(calls.contains("latch agents lines"), "{calls}");
    for call in ["agents new", "kitchen open", "attach"] {
        assert!(!calls.contains(call), "{call}: {calls}");
    }

    assert!(!mac.unfinished().exists(), "no create is pending either");

    // Then the number, yes to its folder, and Enter; a kitchen that waits
    // for Claude's first-run screens can't start it.
    mac.write("first-run", "");
    mac.write("old-kitchen", "");
    let out = mac.answering("\nRobin\n\n\n");
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = line["error"]["message"].as_str().unwrap();
    assert!(
        message.ends_with("open --detach --resume` failed: timed out"),
        "{line}"
    );
    let calls = mac.calls();
    assert!(calls.contains("kitchen open --detach"), "{calls}");
    assert!(!calls.contains("attach"), "{calls}");
    assert!(mac.log().contains("timed out"), "{}", mac.log());

    // An attach that fails says so, and how to open the agent.
    std::fs::remove_file(mac.fakes.path().join("first-run")).unwrap();
    mac.write("no-tty", "");
    let out = mac.answering("\nRobin\n\n\n");
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    let back = "cd ~/Plow/agents/robin && ~/.local/bin/kitchen attach";
    assert_eq!(line["error"]["next"], back, "{line}");
    assert!(mac.log().contains("not a terminal"), "{}", mac.log());
}

// As the Mac app runs it: every answer is a flag, and the tools and latch's
// host are as they were.
#[test]
fn flags_answer_every_question_setup_asks() {
    let mac = Mac::new(true);
    let folder = mac.home.path().join("code/robin hood");
    let flags = "--name=-Robin --line=ln_1 --yes --tools-as-is";
    let first = said(&mac.flagged(&folder, flags));
    assert!(first.contains("Text -Robin at +15550000001"), "{first}");
    for asked in [
        "Install them now?",
        "Enter option",
        "Name your agent",
        "Press Enter",
    ] {
        assert!(!first.contains(asked), "{asked}: {first}");
    }
    let calls = mac.calls();
    assert!(calls.contains("--name=-Robin --line ln_1"), "{calls}");
    assert!(calls.contains("attached in "), "{calls}");
    assert!(!calls.contains("latch serve"), "{calls}");
    // Its credential is out of the folder, which only links to it, and out
    // of what a checkout there would commit.
    let store = mac.home.path().join("Library");
    let kept = std::fs::read_link(folder.join(".plow/agent.env")).unwrap();
    assert!(kept.starts_with(&store) && kept.is_file(), "{kept:?}");
    let ignored = std::fs::read_to_string(folder.join(".plow/.gitignore")).unwrap();
    assert_eq!(ignored, "*\n");
    // Outside ~/Plow/agents even a new folder is Claude Code's to ask about.
    assert_eq!(mac.claude_config()["projects"], serde_json::Value::Null);

    // The same again keeps the agent, and updates nothing.
    said(&mac.flagged(&folder, flags));
    let calls = mac.calls();
    for call in ["agents new", " update", "latch serve"] {
        assert!(!calls.contains(call), "{call}: {calls}");
    }

    // What it says to run again is this setup, flags included.
    std::fs::remove_file(mac.fakes.path().join("tmux")).unwrap();
    std::fs::remove_file(mac.fakes.path().join("brew")).unwrap();
    let out = mac.flagged(&folder, flags);
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    let next = line["error"]["next"].as_str().unwrap();
    let folder = folder.display();
    let again =
        format!("setup '--folder={folder}' '--name=-Robin' '--line=ln_1' --yes --tools-as-is");
    assert!(next.ends_with(&again), "{line}");
}

// Rerun, the app's command goes on from wherever it stopped: one agent, on
// the one line it was given, which by then the agent itself holds.
#[test]
fn the_same_command_again_makes_no_second_agent() {
    let mac = Mac::new(true);
    let folder = mac.home.path().join("Plow/agents/robin");
    let setup = || mac.flagged(&folder, "--name=Robin --line=ln_1 --yes --tools-as-is");
    let key = || {
        let calls = mac.calls();
        let create = calls.lines().find(|call| call.contains("agents new"));
        let key = create.and_then(|create| create.split("--idempotency-key ").nth(1));
        key.map(|key| key.split(' ').next().unwrap().to_string())
    };
    // Terminal closed as latch makes the agent: asked again with its key.
    mac.write("killed", "");
    assert!(!setup().status.success());
    let first = key().unwrap();
    // Until it's done, the folder isn't ready for another agent.
    let mut check = Command::new(env!("CARGO_BIN_EXE_plow"));
    check.args(["install", "claude", "--files-only", "--check"]);
    check.arg("--new-agent-folder").arg(&folder);
    let check = check.env("HOME", mac.home.path()).output().unwrap();
    let refused = String::from_utf8_lossy(&check.stderr).contains("hasn't finished");
    assert!(refused, "{check:?}");
    let store = mac
        .home
        .path()
        .join("Library/Application Support/Plow/agents");
    // What latch wrote before it was stopped, which may be a credential.
    let left = || {
        let kept = std::fs::read_dir(&store).unwrap();
        let kept = kept.map(|kept| kept.unwrap().path().join(".agent.env.latch-new"));
        kept.filter(|left| left.exists()).count()
    };
    assert!(!setup().status.success());
    assert_eq!(left(), 1);
    std::fs::remove_file(mac.fakes.path().join("killed")).unwrap();
    // Then the agent is made, but its team can't start.
    mac.write("first-run", "");
    mac.write("old-kitchen", "");
    assert!(!setup().status.success());
    assert_eq!(key().unwrap(), first);
    assert_eq!(left(), 0);
    // Stopped once the credential was in place, latch leaves both.
    let kept = std::fs::read_link(folder.join(".plow/agent.env")).unwrap();
    std::fs::write(kept.with_file_name(".agent.env.latch-new"), "").unwrap();
    std::fs::remove_file(mac.fakes.path().join("first-run")).unwrap();
    mac.write("line-held", "");
    said(&setup());
    assert_eq!(key(), None, "{}", mac.calls());
    assert!(left() == 0 && kept.is_file());

    // The app's Remove Agent finds the credential by the uid it names, one
    // folder down in its store, and deletes both; the same command then
    // makes a new agent.
    assert_eq!(kept.parent().unwrap().parent().unwrap(), store);
    assert_eq!(kept.file_name().unwrap(), "agent.env");
    let named = std::fs::read_to_string(&kept).unwrap();
    assert!(named.contains("# plow-agent-uid: u1"), "{named}");
    std::fs::remove_file(&kept).unwrap();
    std::fs::remove_dir(kept.parent().unwrap()).unwrap();
    std::fs::remove_file(mac.fakes.path().join("line-held")).unwrap();
    said(&setup());
    assert_ne!(key().unwrap(), first);
}

// Setup keeps what it hasn't finished in Plow's own folder. One found in the
// team's folder, as an older plow left it, may have made an agent already:
// setup says so and makes none, with a line or without.
#[test]
fn an_unfinished_setup_in_the_folder_is_never_carried_on() {
    let mac = Mac::new(true);
    let folder = mac.home.path().join("code/robin");
    let left = folder.join(".plow/setup.json");
    std::fs::create_dir_all(left.parent().unwrap()).unwrap();
    let saved = r#"{"key":"0123456789abcdef0123456789abcdef","line":"ln_9","name":"Wren"}"#;
    std::fs::write(&left, saved).unwrap();
    for flags in ["--line=ln_1 --yes", "--no-line --yes"] {
        let out = mac.flagged(&folder, flags);
        let calls = mac.calls();
        assert!(
            !calls.contains("agents new") && !calls.contains("kitchen open"),
            "{calls}"
        );
        let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        let message = line["error"]["message"].as_str().unwrap();
        assert!(message.contains(left.to_str().unwrap()) && message.contains("may have made"));
        assert_eq!(std::fs::read_to_string(&left).unwrap(), saved);
    }
    // Once the person has looked and deleted it, setup makes the agent.
    std::fs::remove_file(&left).unwrap();
    said(&mac.flagged(&folder, "--line=ln_1 --yes"));
    assert!(
        mac.calls().contains("--name=robin --line ln_1"),
        "{}",
        mac.calls()
    );
}

// What the flags name is what the person gets: a setup already in the folder,
// finished or not, goes on only as the same name and line.
#[test]
fn another_name_or_line_than_the_folders_setup_is_refused() {
    let mac = Mac::new(true);
    let folder = mac.home.path().join("code/robin");
    // The way on it gives works as it is: here for the line its own agent
    // may hold, which the app no longer lists as free.
    let way_on = || {
        let out = mac.flagged(&folder, "--name=Wren --line=ln_1 --yes --tools-as-is");
        let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        let next = line["error"]["next"].as_str().unwrap().to_string();
        let mut shell = Command::new("/bin/sh");
        for (name, value) in mac.command().get_envs() {
            shell.env(name, value.unwrap_or_default());
        }
        said(&mac.answer(shell.args(["-c", &next]), ""));
        assert!(!mac.calls().contains("latch serve"), "{next}");
    };
    let refused = |finished: bool| {
        for flags in [
            "--name=Wren --line=ln_1 --yes",
            "--name=Robin --line=ln_2 --yes",
            "--no-line --yes",
        ] {
            let out = mac.flagged(&folder, flags);
            let error = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(!out.status.success(), "{finished} {flags}: {error}");
            assert!(error.contains("Robin on +15550000001"), "{error}");
            let calls = mac.calls();
            assert!(
                !calls.contains("agents new") && !calls.contains("kitchen open"),
                "{calls}"
            );
        }
    };
    mac.write("killed", "");
    let same = "--name=Robin --line=ln_1 --yes";
    assert!(!mac.flagged(&folder, same).status.success());
    mac.write("line-held", "");
    refused(false);
    std::fs::remove_file(mac.fakes.path().join("killed")).unwrap();
    way_on();
    assert!(
        mac.calls().contains("--name=Robin --line ln_1"),
        "{}",
        mac.calls()
    );
    refused(true);
    way_on();
    assert!(!mac.calls().contains("agents new"), "{}", mac.calls());
    said(&mac.flagged(&folder, same));
}

// The command setup gives to go on works pasted into a new Terminal window,
// whose PATH lacks the app's latch and whose folder is another.
#[test]
fn the_way_on_from_the_app_works_in_a_new_terminal() {
    let mac = Mac::new(true);
    let home = mac.home.path().canonicalize().unwrap();
    let app = home.join("The App/bin");
    std::fs::create_dir_all(&app).unwrap();
    let latch = app.join("latch");
    std::fs::write(&latch, FAKE.replace("${0##*/} $*", "$0 $*")).unwrap();
    std::fs::set_permissions(&latch, PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(app.join("latch.version"), "latch 1.0").unwrap();
    let run = |name: &str| {
        let mut setup = mac.command();
        let path = format!("{}:{}", app.display(), mac.fakes.path().display());
        setup.current_dir(&home).env("PATH", path);
        setup.args(["--folder=robin", "--line=ln_1", "--yes", "--tools-as-is"]);
        setup.args(["--latch-state-dir=its state", "--credentials-dir=its store"]);
        mac.answer(setup.arg(format!("--name={name}")), "")
    };
    mac.write("killed", "");
    assert!(!run("Robin").status.success());
    std::fs::remove_file(mac.fakes.path().join("killed")).unwrap();
    let out = run("Wren");
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    let next = line["error"]["next"].as_str().unwrap();

    let mut shell = Command::new("/bin/sh");
    for (name, value) in mac.command().get_envs() {
        shell.env(name, value.unwrap_or_default());
    }
    said(&mac.answer(shell.args(["-c", next]).current_dir("/"), ""));
    let calls = mac.calls();
    let made = format!("{} agents new", latch.display());
    let made = calls.lines().find(|call| call.starts_with(&made));
    let made = made.unwrap_or_else(|| panic!("{next}: {calls}"));
    assert!(
        made.contains(&format!("in {}", home.join("its state").display())),
        "{made}"
    );
    let kept = std::fs::read_link(home.join("robin/.plow/agent.env")).unwrap();
    assert!(
        kept.starts_with(home.join("its store")) && kept.is_file(),
        "{kept:?}"
    );
}

// A development build of the app has its own latch login and store. The
// login is only latch's: kitchen and the agent aren't given it.
#[test]
fn setup_uses_the_latch_login_and_credentials_folder_it_is_given() {
    let mac = Mac::new(true);
    let folder = mac.home.path().join("code/robin");
    let (state, store) = (
        mac.home.path().join("dev state"),
        mac.home.path().join("dev store"),
    );
    let mut setup = mac.command();
    setup.env("LATCH_STATE_DIR", "/session");
    setup.args(["--line=ln_1", "--yes"]);
    for (flag, dir) in [
        ("folder", &folder),
        ("latch-state-dir", &state),
        ("credentials-dir", &store),
    ] {
        setup.arg(format!("--{flag}={}", dir.display()));
    }
    said(&mac.answer(&mut setup, ""));
    let calls = mac.calls();
    let given = format!(" in {}", state.display());
    for call in [
        "latch status --local",
        "latch agents lines",
        "latch agents new",
        "latch serve",
    ] {
        let mut calls = calls
            .lines()
            .filter(|line| line.starts_with(call))
            .peekable();
        assert!(
            calls.peek().is_some() && calls.all(|line| line.contains(&given)),
            "{call}"
        );
    }
    let mut kitchen = calls.lines().filter(|line| line.starts_with("kitchen "));
    assert!(
        kitchen.all(|line| !line.contains("state") && !line.contains("/session")),
        "{calls}"
    );
    let kept = std::fs::read_link(folder.join(".plow/agent.env")).unwrap();
    assert!(kept.starts_with(&store) && kept.is_file(), "{kept:?}");

    let mut help = Command::new(env!("CARGO_BIN_EXE_plow"));
    let help = help.args(["setup", "--help"]).output().unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("--folder"));
    assert!(!help.contains("--credentials-dir") && !help.contains("--latch-state-dir"));
}

#[test]
fn a_team_without_a_line_gets_no_agent() {
    let mac = Mac::new(true);
    let folder = mac.home.path().join("Plow/agents/ada");
    let said = said(&mac.flagged(&folder, "--no-line --yes"));
    assert!(said.contains("Opening ada") && !said.contains("Text ada"));
    let calls = mac.calls();
    assert!(calls.contains("attached in"), "{calls}");
    // Nor latch's host, which needs the Plow sign-in this skips.
    for call in ["latch agents", "latch status", "latch login", "latch serve"] {
        assert!(!calls.contains(call), "{call}: {calls}");
    }
    // Trusted as setup makes it, and once only: what the person then says of
    // it stands when a rerun opens the same team.
    let real = folder.canonicalize().unwrap();
    let mut config = mac.claude_config();
    let trusted = &mut config["projects"][real.to_str().unwrap()]["hasTrustDialogAccepted"];
    assert_eq!(*trusted, true);
    *trusted = false.into();
    std::fs::write(mac.home.path().join(".claude.json"), config.to_string()).unwrap();
    assert!(mac.flagged(&folder, "--no-line --yes").status.success());
    assert_eq!(mac.claude_config(), config);
}

#[test]
fn nothing_is_made_until_claude_is_signed_in() {
    for flags in ["--yes --line ln_1", "--yes --no-line"] {
        let mac = Mac::new(true);
        mac.write("no-login", "");
        let folder = mac.home.path().join("Plow/agents/robin");
        let out = mac.flagged(&folder, flags);
        assert!(!out.status.success(), "{out:?}");
        assert!(!folder.exists());
        let calls = mac.calls();
        assert!(calls.contains("claude auth login"), "{calls}");
        assert!(
            !calls.contains("latch agents") && !calls.contains("kitchen open"),
            "{calls}"
        );
    }
}
