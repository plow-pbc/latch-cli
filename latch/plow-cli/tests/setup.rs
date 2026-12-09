//! `plow setup` in a throwaway home, with stand-ins for each installer and
//! program it runs, each of which notes its arguments in `$HOME/calls`.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

use sha2::Digest;

/// Every program setup finds or installs: it notes the call, says
/// `$0.version`, takes `$0.newer` as its update (or prints `$0.answer`),
/// and signs Claude in; its requests fail while `~/key-overrides-login` is there.
const FAKE: &str = r#"#!/bin/sh
echo "${0##*/} $*" >> "$HOME/calls"
case "$1" in
  --version) cat "$0.version" ;;
  update) if [ -e "$0.newer" ]; then mv "$0.newer" "$0.version"; echo '{"updated":true}'; else cat "$0.answer"; fi ;;
  auth) [ "$2" = status ] || { echo 'opening your browser' >&2; : > "$HOME/signed-in"; }; [ -e "$HOME/signed-in" ] ;;
  -p) [ ! -e "$HOME/key-overrides-login" ] ;;
esac
"#;

/// curl: latch's release files from `$FAKES/latch-cli`, and with `-o FILE`
/// the other installers, each a script that installs the program at 1.0.
/// With `$FAKES/cut`, a download breaks off after a first line that would run.
const CURL: &str = r#"#!/bin/sh
echo "curl $*" >> "$HOME/calls"
case "$2" in https://releases.plow.co/*) exec cat "$FAKES/${2#https://releases.plow.co/}" ;; esac
case "$2" in *claude.ai*) t=claude ;; *) t=kitchen ;; esac
if [ -e "$FAKES/cut" ]; then echo ': > ~/ran' > "$4"; exit 18; fi
echo "mkdir -p ~/.local/bin; cp '$FAKES/fake' ~/.local/bin/$t; echo '$t 1.0' > ~/.local/bin/$t.version" > "$4"
"#;

const BREW: &str = r#"#!/bin/sh
echo "brew $*" >> "$HOME/calls"
cp "$FAKES/fake" "$FAKES/$2"
"#;

/// latch's install.sh: it installs latch at 1.0.
const LATCH_INSTALL: &str = "echo \"install.sh $*\" >> \"$HOME/calls\"
mkdir -p ~/.local/bin; cp \"$FAKES/fake\" ~/.local/bin/latch; echo 'latch 1.0' > ~/.local/bin/latch.version
";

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
        mac.latch_release(LATCH_INSTALL, LATCH_INSTALL, &mac.key);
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

    /// latch's newest release, serving `script` as its install.sh, with a
    /// SHA256SUMS that lists `listed`'s hash, signed by `signer`.
    fn latch_release(&self, script: &str, listed: &str, signer: &minisign::KeyPair) {
        let sign = |bytes: &[u8]| {
            let comment = format!("latch {TAG}");
            let signature = minisign::sign(None, &signer.sk, bytes, Some(&comment), None);
            signature.unwrap().to_string()
        };
        let release = self.fakes.path().join(format!("latch-cli/releases/{TAG}"));
        std::fs::create_dir_all(&release).unwrap();
        let latest = format!(r#"{{"tag":"{TAG}","build":1}}"#);
        let hash = sha2::Sha256::digest(listed.as_bytes());
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        let sums = format!("{hash}  install.sh\n");
        for (file, bytes) in [
            (release.join("../../latest.json"), latest.as_bytes()),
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

    fn setup(&self) -> Output {
        self.command().output().unwrap()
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
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN");
        command
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.home.path().join("calls")).unwrap_or_default()
    }
}

fn said(out: &Output) -> String {
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn setup_installs_what_is_missing_then_only_updates_through_each_tools_updater() {
    let mac = Mac::new(true);
    let first = said(&mac.setup());
    assert!(first.starts_with("   ▄▄▄██▄▄ "), "the logo first: {first}");
    for line in [
        "latch: installed latch 1.0",
        "kitchen: installed kitchen 1.0",
    ] {
        assert!(first.contains(line), "{first}");
    }
    let calls = mac.calls();
    assert!(calls.contains("brew install tmux"), "{calls}");
    assert!(
        calls.contains("curl -fsSL https://claude.ai/install.sh"),
        "{calls}"
    );
    assert!(calls.contains("claude auth login"), "{calls}");
    assert!(
        calls.contains(&format!("install.sh {TAG} --non-interactive")),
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
        "latch: latch 9.0, repaired",
        &format!(
            "start it again with '{}' serve",
            bin.join("latch").display()
        ),
        "kitchen: updated from kitchen 1.0 to kitchen 1.1",
        "Claude Code: signed in",
    ] {
        assert!(again.contains(line), "{again}");
    }
    let calls = mac.calls();
    assert!(
        calls.contains("latch update") && calls.contains("kitchen update"),
        "{calls}"
    );
    for installs in ["curl", "brew", "auth login"] {
        assert!(!calls.contains(installs), "{calls}");
    }
}

#[test]
fn latchs_installer_runs_only_as_its_signed_release_lists_it() {
    let other_key = Mac::new(true);
    let foreign = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    other_key.latch_release(LATCH_INSTALL, LATCH_INSTALL, &foreign);
    let tampered = Mac::new(true);
    tampered.latch_release(LATCH_INSTALL, "another install.sh", &tampered.key);
    for (mac, why) in [
        (other_key, "latest.json is not signed with the release key"),
        (
            tampered,
            "its install.sh is not the one v0.1.0-1's SHA256SUMS lists",
        ),
    ] {
        let out = mac.setup();
        let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(line["error"]["code"], "bad_signature", "{line}");
        assert!(
            line["error"]["message"].as_str().unwrap().contains(why),
            "{line}"
        );
        assert!(!mac.home.path().join(".local/bin/latch").exists());
    }
}

#[test]
fn an_installer_that_did_not_all_arrive_never_runs() {
    let mac = Mac::new(true);
    mac.write("cut", "");
    let out = mac.setup();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["message"], "claude did not install");
    assert!(!mac.home.path().join("ran").exists());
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
    std::fs::write(mac.home.path().join("key-overrides-login"), "").unwrap();
    let out = mac
        .command()
        .env("ANTHROPIC_API_KEY", "stale")
        .output()
        .unwrap();
    let line: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["code"], "needs_setup");
    let next = line["error"]["next"].as_str().unwrap();
    assert_eq!(next, "unset ANTHROPIC_API_KEY, then run plow setup again");
    assert!(!mac.calls().contains("auth login"), "{}", mac.calls());
}
