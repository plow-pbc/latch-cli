//! plow's install.sh in a throwaway home, from a stand-in release on a
//! stand-in Mac: how it puts plow on PATH.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use sha2::Digest;

const TAG: &str = "plow-v0.1.0-1";
const LINE: &str = r#"export PATH="$HOME/.local/bin:$PATH""#;

/// A release in `fakes` that curl serves, whose plow vouches for its own
/// signatures, and a Mac whose codesign and Gatekeeper vouch for that plow.
fn release(fakes: &Path) {
    let program = |name: &str, script: &str| {
        let path = fakes.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    program("curl", r#"cp "$FAKES/${6##*/}" "$5""#);
    program(
        "uname",
        r#"case "$1" in -s) echo Darwin ;; -m) echo arm64 ;; esac"#,
    );
    program("codesign", "");
    program("spctl", "");
    let folder = fakes.join(format!("{TAG}-aarch64-apple-darwin"));
    std::fs::create_dir(&folder).unwrap();
    program(&format!("{TAG}-aarch64-apple-darwin/plow"), "echo plow 1.0");
    let archive = format!("{TAG}-aarch64-apple-darwin.tar.gz");
    let packed = Command::new("tar")
        .current_dir(fakes)
        .args([
            "-czf",
            &archive,
            folder.file_name().unwrap().to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(packed.success());
    let hash = sha2::Sha256::digest(std::fs::read(fakes.join(&archive)).unwrap());
    let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    let sums = format!("{hash}  {archive}\n");
    std::fs::write(fakes.join("SHA256SUMS"), sums).unwrap();
    std::fs::write(fakes.join("SHA256SUMS.minisig"), "").unwrap();
}

/// install.sh run by `shell`'s user in `home`, with `path` as PATH after
/// the stand-ins; what it printed.
fn install(home: &Path, fakes: &Path, shell: &str, path: &str) -> String {
    let out = Command::new("sh")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
        .arg(TAG)
        .env_clear()
        .env("HOME", home)
        .env("SHELL", shell)
        .env("FAKES", fakes)
        .env("PATH", format!("{}:{path}", fakes.display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_zsh_users_profile_gets_plows_folder_once() {
    let (home, fakes) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    release(fakes.path());
    let said = install(home.path(), fakes.path(), "/bin/zsh", "/usr/bin:/bin");
    assert!(
        said.contains(&format!("open a new one or run: {LINE}")),
        "{said}"
    );
    assert!(home.path().join(".local/bin/plow").is_file());
    install(home.path(), fakes.path(), "/bin/zsh", "/usr/bin:/bin");
    let profile = std::fs::read_to_string(home.path().join(".zprofile")).unwrap();
    assert_eq!(profile, format!("{LINE}  # added by plow's installer\n"));

    // With the folder on PATH, nothing is said of it.
    let on_path = format!("{}/.local/bin:/usr/bin:/bin", home.path().display());
    let said = install(home.path(), fakes.path(), "/bin/zsh", &on_path);
    assert!(!said.contains("PATH"), "{said}");
}

#[test]
fn a_bash_profile_that_already_has_the_folder_is_left_alone() {
    let (home, fakes) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    release(fakes.path());
    let latchs = format!("# mine\n{LINE}  # added by latch's installer");
    std::fs::write(home.path().join(".bash_profile"), &latchs).unwrap();
    install(home.path(), fakes.path(), "/bin/bash", "/usr/bin:/bin");
    let login = std::fs::read_to_string(home.path().join(".bash_profile")).unwrap();
    assert_eq!(login, latchs);
    let rc = std::fs::read_to_string(home.path().join(".bashrc")).unwrap();
    assert_eq!(rc, format!("{LINE}  # added by plow's installer\n"));
}
