//! `plow setup` in a throwaway home, with stand-ins for each installer and
//! program it runs, each of which notes its arguments in `$HOME/calls`.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

/// Every program setup finds or installs: it notes the call, says
/// `$0.version`, takes `$0.newer` as its update, and signs Claude in.
const FAKE: &str = r#"#!/bin/sh
echo "${0##*/} $*" >> "$HOME/calls"
case "$1" in
  --version) cat "$0.version" ;;
  update) [ ! -e "$0.newer" ] || mv "$0.newer" "$0.version" ;;
  auth) [ "$2" = status ] || : > "$HOME/signed-in"; [ -e "$HOME/signed-in" ] ;;
esac
"#;

/// The installers: each prints a script that installs the program, at 1.0.
const CURL: &str = r#"#!/bin/sh
echo "curl $*" >> "$HOME/calls"
case "$*" in *claude.ai*) t=claude ;; *latch-cli*) t=latch ;; *) t=kitchen ;; esac
echo "mkdir -p ~/.local/bin; cp '$FAKES/fake' ~/.local/bin/$t; echo '$t 1.0' > ~/.local/bin/$t.version"
"#;

const BREW: &str = r#"#!/bin/sh
echo "brew $*" >> "$HOME/calls"
cp "$FAKES/fake" "$FAKES/$2"
"#;

struct Mac {
    home: tempfile::TempDir,
    fakes: tempfile::TempDir,
}

impl Mac {
    /// A Mac with nothing of setup's yet: only the system's own tools, and
    /// Homebrew if `brew`.
    fn new(brew: bool) -> Mac {
        let mac = Mac {
            home: tempfile::tempdir().unwrap(),
            fakes: tempfile::tempdir().unwrap(),
        };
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

    fn write(&self, name: &str, script: &str) {
        let path = self.fakes.path().join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// `NAME` installed in ~/.local/bin at `version`, updating to `newer`.
    fn installed(&self, name: &str, version: &str, newer: Option<&str>) {
        let bin = self.home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(self.fakes.path().join("fake"), bin.join(name)).unwrap();
        std::fs::write(bin.join(format!("{name}.version")), version).unwrap();
        if let Some(newer) = newer {
            std::fs::write(bin.join(format!("{name}.newer")), newer).unwrap();
        }
    }

    fn setup(&self) -> Output {
        let _ = std::fs::remove_file(self.home.path().join("calls"));
        Command::new(env!("CARGO_BIN_EXE_plow"))
            .arg("setup")
            .env("HOME", self.home.path())
            .env("PATH", self.fakes.path())
            .env("FAKES", self.fakes.path())
            .output()
            .unwrap()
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
fn setup_installs_what_is_missing_signs_claude_in_and_then_changes_nothing() {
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

    let again = said(&mac.setup());
    for line in [
        "latch: latch 1.0, the newest",
        "kitchen: kitchen 1.0, the newest",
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
fn setup_updates_only_through_each_tools_updater_and_never_installs_over_one() {
    let mac = Mac::new(false);
    mac.installed("tmux", "", None);
    mac.installed("claude", "2.0 (Claude Code)", None);
    // Newer than any release: only installing over it could take it back.
    mac.installed("latch", "latch 9.0", None);
    mac.installed("kitchen", "kitchen 1.0", Some("kitchen 1.1"));
    std::fs::write(mac.home.path().join("signed-in"), "").unwrap();
    let said = said(&mac.setup());
    assert!(said.contains("latch: latch 9.0, the newest"), "{said}");
    assert!(
        said.contains("kitchen: updated from kitchen 1.0 to kitchen 1.1"),
        "{said}"
    );
    assert!(said.contains("Claude Code: signed in"), "{said}");
    assert!(!mac.calls().contains("curl"), "{}", mac.calls());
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
