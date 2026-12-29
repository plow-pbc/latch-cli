//! Updates from a local release server, signed with a key made for each
//! test; the release's install-binary.sh is a stand-in that writes down
//! what it was given. Nothing here reaches the real releases.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::*;
use crate::failure::Exit;

/// A release server: the files under `/latch-cli/`, by path, which a test may
/// change; and how many requests it saw.
struct Server {
    url: String,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    requests: Arc<Mutex<usize>>,
}

fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/latch-cli", listener.local_addr().unwrap());
    let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let requests: Arc<Mutex<usize>> = Arc::default();
    let (shared, seen) = (files.clone(), requests.clone());
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            *seen.lock().unwrap() += 1;
            let path = first.split(' ').nth(1).unwrap_or_default();
            let file = path
                .strip_prefix("/latch-cli/")
                .and_then(|path| shared.lock().unwrap().get(path).cloned());
            let (status, body) = match file {
                Some(body) => ("200 OK", body),
                None => ("404 Not Found", Vec::new()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(head.as_bytes());
            let _ = socket.write_all(&body);
        }
    });
    Server {
        url,
        files,
        requests,
    }
}

/// A signing key made for one test.
struct Key {
    pair: minisign::KeyPair,
}

impl Key {
    fn new() -> Key {
        Key {
            pair: minisign::KeyPair::generate_unencrypted_keypair().unwrap(),
        }
    }

    fn public(&self) -> PublicKey {
        PublicKey::from_base64(&self.pair.pk.to_base64()).unwrap()
    }

    /// Signed as the release workflow signs, with the trusted comment
    /// `comment` (`latch <tag>`).
    fn sign(&self, bytes: &[u8], comment: &str) -> Vec<u8> {
        minisign::sign(
            Some(&self.pair.pk),
            &self.pair.sk,
            bytes,
            Some(comment),
            None,
        )
        .unwrap()
        .to_string()
        .into_bytes()
    }
}

struct World {
    dir: tempfile::TempDir,
    server: Server,
    key: Key,
    state: StateDir,
}

impl World {
    fn new() -> World {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.dev/tests");
        std::fs::create_dir_all(&parent).unwrap();
        let dir = tempfile::tempdir_in(parent).unwrap();
        let state = StateDir {
            path: dir.path().join("state"),
        };
        std::fs::create_dir_all(&state.path).unwrap();
        World {
            dir,
            server: serve(),
            key: Key::new(),
            state,
        }
    }

    fn source(&self) -> Source {
        Source {
            url: self.server.url.clone(),
            program: "latch",
            key: self.key.public(),
            signer: None,
        }
    }

    fn put(&self, path: &str, bytes: Vec<u8>) {
        self.server
            .files
            .lock()
            .unwrap()
            .insert(path.to_string(), bytes);
    }

    /// `folder/SHA256SUMS`, signed with `comment`.
    fn put_sums(&self, folder: &str, sums: String, comment: &str) {
        self.put(
            &format!("{folder}/SHA256SUMS.minisig"),
            self.key.sign(sums.as_bytes(), comment),
        );
        self.put(&format!("{folder}/SHA256SUMS"), sums.into_bytes());
    }

    /// Where the stand-in install-binary.sh writes its arguments.
    fn installed(&self) -> PathBuf {
        self.dir.path().join("installed")
    }

    /// Release `build` (tag v0.1.0-<build>), signed, with this platform's
    /// archive.
    fn release(&self, build: u64) -> Release {
        let release = Release::named(&format!("v0.1.0-{build}")).unwrap();
        let name = format!("latch-{}-{}", release.tag, target().unwrap());
        let made = self.dir.path().join(format!("made-{build}"));
        let folder = made.join(&name);
        std::fs::create_dir_all(&folder).unwrap();
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho installing\n\
             [ -e '{}' ] && {{ echo 'cannot replace latch' >&2; exit 1; }}\nexit 0\n",
            self.installed().display(),
            self.failing().display()
        );
        std::fs::write(folder.join("install-binary.sh"), script).unwrap();
        std::fs::write(folder.join("latch"), format!("build {build}\n")).unwrap();
        let archive = made.join(format!("{name}.tar.gz"));
        let tar = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&made)
            .arg(&name)
            .status()
            .unwrap();
        assert!(tar.success());
        let archive = std::fs::read(archive).unwrap();
        let sums = format!(
            "{}  {name}.tar.gz\n{}  install.sh\n",
            to_hex(&Sha256::digest(&archive)),
            "0".repeat(64)
        );
        let folder = format!("releases/{}", release.tag);
        self.put(&format!("{folder}/{name}.tar.gz"), archive);
        self.put_sums(&folder, sums, &format!("latch {}", release.tag));
        release
    }

    /// `latest.json`, signed, naming `release`.
    fn latest(&self, release: &Release) {
        let bytes = serde_json::to_vec(release).unwrap();
        let comment = format!("latch {}", release.tag);
        self.put("latest.json.minisig", self.key.sign(&bytes, &comment));
        self.put("latest.json", bytes);
    }

    /// While this file exists, the stand-in installer fails.
    fn failing(&self) -> PathBuf {
        self.dir.path().join("fail-install")
    }

    fn trace_log(&self) -> String {
        std::fs::read_to_string(self.state.path.join(crate::trace::FILE)).unwrap_or_default()
    }

    fn arguments(&self) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(self.installed()).ok()?;
        Some(text.lines().map(str::to_string).collect())
    }
}

/// A newer build goes in through its own installer, into the folder the
/// running latch is in (here ~/bin, not the installer's ~/.local/bin).
#[tokio::test]
async fn a_newer_build_is_installed_by_its_own_installer_where_latch_runs() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    std::fs::create_dir_all(world.state.path.join("plugins/gog")).unwrap();
    let bin = world.dir.path().join("home/bin");
    let answer = update(
        &world.state,
        &world.source(),
        Some(1327),
        Some(&bin),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        answer,
        json!({"updated": true, "from": 1327, "to": {"tag": "v0.1.0-1328", "build": 1328}})
    );
    let state = world.state.path.canonicalize().unwrap();
    let arguments = world.arguments().expect("install-binary.sh ran");
    assert_eq!(
        arguments[..6],
        [
            "--state-dir",
            state.to_str().unwrap(),
            "--bin-dir",
            bin.to_str().unwrap(),
            "--non-interactive",
            "--no-browser"
        ]
    );
    assert!(
        arguments[6].ends_with(&format!("latch-v0.1.0-1328-{}/latch", target().unwrap())),
        "{arguments:?}"
    );
}

/// On Linux, latch is installed where this one runs from; on macOS the
/// installer replaces the app every link leads into.
/// The installer stops the host: one `serve -d` started runs again, and
/// one that ran in a terminal is said to be stopped, with what starts it.
#[test]
fn an_update_says_what_became_of_the_host() {
    assert_eq!(host_after(false, false, false), None);
    assert_eq!(
        host_after(true, false, true),
        Some(json!({"running": true}))
    );
    assert_eq!(
        host_after(true, true, false),
        Some(json!({"running": false, "next": "latch serve"}))
    );
    assert_eq!(
        host_after(true, false, false),
        Some(json!({"running": false, "next": "latch serve --foreground"}))
    );
}

#[test]
fn an_update_installs_where_this_latch_runs() {
    let here = std::env::current_exe().unwrap();
    if cfg!(target_os = "macos") {
        assert_eq!(bin_dir(), None);
    } else {
        assert_eq!(bin_dir().as_deref(), here.parent());
    }
}

#[tokio::test]
async fn check_says_what_is_newer_and_installs_nothing() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let answer = update(&world.state, &world.source(), Some(1327), None, None, true)
        .await
        .unwrap();
    assert_eq!(
        answer,
        json!({"current": 1327, "latest": {"tag": "v0.1.0-1328", "build": 1328}, "available": true})
    );
    let answer = update(&world.state, &world.source(), Some(1328), None, None, true)
        .await
        .unwrap();
    assert_eq!(answer["available"], false);
    assert_eq!(world.arguments(), None);
}

#[tokio::test]
async fn an_older_build_is_installed_only_when_its_tag_is_named() {
    let world = World::new();
    let older = world.release(1326);
    world.latest(&older);
    let answer = update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap();
    assert_eq!(answer["updated"], false);
    assert_eq!(world.arguments(), None);

    let answer = update(
        &world.state,
        &world.source(),
        Some(1327),
        None,
        Some("v0.1.0-1326"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer["to"]["build"], 1326);
    assert!(world.arguments().is_some());
}

#[tokio::test]
async fn a_corrupted_archive_fails_before_anything_is_replaced() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let name = format!(
        "releases/v0.1.0-1328/latch-v0.1.0-1328-{}.tar.gz",
        target().unwrap()
    );
    let mut archive = world.server.files.lock().unwrap()[&name].clone();
    let last = archive.len() - 1;
    archive[last] ^= 1;
    world.put(&name, archive);
    let failure = update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "bad_download", "{}", failure.message);
    assert_eq!(world.arguments(), None);
}

/// What tar and the installer print goes to trace.log, never this
/// command's stdout or stderr, whether they succeed or fail.
#[tokio::test]
async fn what_tar_and_the_installer_print_goes_to_trace_log() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    std::fs::write(world.failing(), "").unwrap();
    let failure = update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "install_failed", "{}", failure.message);
    assert!(failure.message.contains("trace.log"), "{}", failure.message);
    let traced = world.trace_log();
    assert!(
        traced.contains("installing\ncannot replace latch\n"),
        "{traced}"
    );

    std::fs::remove_file(world.failing()).unwrap();
    update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap();
    assert!(
        world.trace_log().ends_with("installing\n"),
        "{}",
        world.trace_log()
    );

    // An archive its sums list, but no archive: tar's complaint goes there too.
    let name = format!(
        "releases/v0.1.0-1329/latch-v0.1.0-1329-{}.tar.gz",
        target().unwrap()
    );
    let release = world.release(1329);
    world.latest(&release);
    let garbage = b"not a tarball".to_vec();
    let sums = format!(
        "{}  {}\n",
        to_hex(&Sha256::digest(&garbage)),
        name.rsplit('/').next().unwrap()
    );
    world.put(&name, garbage);
    world.put_sums("releases/v0.1.0-1329", sums, "latch v0.1.0-1329");
    let before = world.trace_log().len();
    let failure = update(&world.state, &world.source(), Some(1328), None, None, false)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "bad_download", "{}", failure.message);
    assert!(world.trace_log().len() > before, "tar said nothing");
}

#[tokio::test]
async fn an_unsigned_or_wrongly_signed_release_is_refused() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    // Signed with another key.
    let other = Key::new();
    let sums = world.server.files.lock().unwrap()["releases/v0.1.0-1328/SHA256SUMS"].clone();
    let signed = other.sign(&sums, "latch v0.1.0-1328");
    world.put("releases/v0.1.0-1328/SHA256SUMS.minisig", signed);
    let failure = update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap_err();
    assert_eq!(
        (failure.code.as_str(), failure.exit),
        ("bad_signature", Exit::Denied)
    );
    // Not signed at all.
    world
        .server
        .files
        .lock()
        .unwrap()
        .remove("releases/v0.1.0-1328/SHA256SUMS.minisig");
    let failure = update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "bad_signature");
    assert!(
        failure.message.contains("is not signed"),
        "{}",
        failure.message
    );
    // A latest.json someone else signed names nothing.
    world.put(
        "latest.json.minisig",
        other.sign(b"{}", "latch v0.1.0-1328"),
    );
    let failure = update(&world.state, &world.source(), Some(1327), None, None, true)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "bad_signature");
    assert_eq!(world.arguments(), None);
}

/// Plow's other programs' releases are signed with the same key: one signed
/// for anything but `latch <tag>` of the release being installed is refused.
#[tokio::test]
async fn a_release_signed_for_another_program_or_tag_is_refused() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let sums = world.server.files.lock().unwrap()["releases/v0.1.0-1328/SHA256SUMS"].clone();
    for comment in ["plow v0.1.0-1328", "latch v0.1.0-1327"] {
        let signed = world.key.sign(&sums, comment);
        world.put("releases/v0.1.0-1328/SHA256SUMS.minisig", signed);
        let failure = update(&world.state, &world.source(), Some(1327), None, None, false)
            .await
            .unwrap_err();
        assert_eq!(failure.code, "bad_signature", "{comment}");
        assert!(failure.message.contains(comment), "{}", failure.message);
    }
    // latest.json signed for plow names nothing.
    world.release(1328);
    let bytes = serde_json::to_vec(&release).unwrap();
    world.put(
        "latest.json.minisig",
        world.key.sign(&bytes, "plow v0.1.0-1328"),
    );
    let failure = update(&world.state, &world.source(), Some(1327), None, None, true)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "bad_signature", "{}", failure.message);
    assert_eq!(world.arguments(), None);
}

/// install.sh's check on a Mac: the file signed as `latch <tag>` of the
/// release it installs passes; one signed for another program or release
/// does not.
#[test]
fn verify_signature_takes_only_the_release_it_is_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let key = Key::new();
    let file = dir.path().join("SHA256SUMS");
    std::fs::write(&file, b"sums\n").unwrap();
    let public = key.pair.pk.to_base64();
    for (comment, passes) in [
        ("latch v0.1.0-1328", true),
        ("plow v0.1.0-1328", false),
        ("latch v0.1.0-1327", false),
    ] {
        std::fs::write(
            dir.path().join("SHA256SUMS.minisig"),
            key.sign(b"sums\n", comment),
        )
        .unwrap();
        let checked = verify_file(&public, "v0.1.0-1328", &file);
        assert_eq!(checked.is_ok(), passes, "{comment}: {checked:?}");
    }
}

#[tokio::test]
async fn a_local_build_never_updates_itself() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let failure = update(&world.state, &world.source(), None, None, None, false)
        .await
        .unwrap_err();
    assert_eq!(failure.code, "local_build");
    assert_eq!(*world.server.requests.lock().unwrap(), 0);
    let answer = update(&world.state, &world.source(), None, None, None, true)
        .await
        .unwrap();
    assert_eq!(answer["available"], false);
    assert_eq!(world.arguments(), None);
}

/// The key latch carries is the release key, DA695E5C4D2D36B9 as minisign
/// shows its id: the key number's bytes, last first.
#[test]
fn latch_carries_the_release_key() {
    let key = minisign::PublicKey::from_base64(RELEASE_KEY).unwrap();
    let id: String = key
        .keynum()
        .iter()
        .rev()
        .map(|b| format!("{b:02X}"))
        .collect();
    assert_eq!(id, "DA695E5C4D2D36B9");
    Source::releases();
}

#[test]
fn only_a_release_tag_names_a_release() {
    assert_eq!(
        Release::named("v0.1.0-1327").unwrap(),
        Release {
            tag: "v0.1.0-1327".into(),
            build: 1327
        }
    );
    for tag in [
        "0.1.0-1327",
        "v0.1.0",
        "v0.1-1327",
        "v0.1.0-main.4",
        "v0.1.0-",
        "v0.1.0-12a",
    ] {
        assert_eq!(Release::named(tag).unwrap_err().code, "bad_tag", "{tag}");
    }
}

/// An update cut off after the installer replaced latch, before it fetched
/// the new pins, leaves this build current with its helpers missing: the
/// next plain update installs this build again, and one with every helper
/// in place does nothing.
#[tokio::test]
async fn a_cut_off_update_is_finished_by_the_next_one() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let state = &world.state.path;
    // An older Camoufox and gog, from the latch the cut-off update replaced.
    std::fs::create_dir_all(state.join("plugins/camoufox/0.0.1")).unwrap();
    std::fs::create_dir_all(state.join("plugins/gog/0.0.1")).unwrap();
    let answer = update(&world.state, &world.source(), Some(1328), None, None, false)
        .await
        .unwrap();
    assert_eq!(answer["updated"], true, "{answer}");
    assert_eq!(answer["to"]["build"], 1328);
    assert_eq!(answer["repaired"], json!(["gog", "camoufox"]));
    let arguments = world.arguments().expect("install-binary.sh ran");
    // This build again: the installer may put latch on PATH.
    assert_eq!(arguments[2..4], ["--browser", "camoufox"]);

    let complete = World::new();
    complete.latest(&complete.release(1328));
    let gog = complete
        .state
        .path
        .join("plugins/gog")
        .join(&crate::google::PIN.version);
    std::fs::create_dir_all(&gog).unwrap();
    std::fs::write(gog.join("gog"), "").unwrap();
    let answer = update(
        &complete.state,
        &complete.source(),
        Some(1328),
        None,
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(answer["updated"], false, "{answer}");
    assert_eq!(complete.arguments(), None);
}

/// An app copied into place, which no installer ran for, lacks the link to
/// it, gog and the Messages reader, until each is where this latch looks.
/// Beside another install, another Plow.app or a link to another latch, it
/// lacks nothing: it must not install itself over that one. Plow Latch.app,
/// the app's name through build 217, is no such install: the installer
/// replaces it, so its default link into it is a link still to make.
#[test]
fn an_app_copied_into_place_says_what_its_install_lacks() {
    let world = World::new();
    let state = &world.state.path;
    let home = tempfile::tempdir_in(world.dir.path()).unwrap();
    let folders = [home.path().join("Applications"), home.path().join("Shared")];
    let latch_in = |folder: &Path, app: &str| {
        let latch = folder.join(app).join("Contents/MacOS/latch");
        std::fs::create_dir_all(latch.parent().unwrap()).unwrap();
        std::fs::write(&latch, "").unwrap();
        latch
    };
    let exe = latch_in(&folders[0], "Plow.app");
    let unfinished =
        |state: &Path| unfinished_in(state, home.path(), &exe, &folders, "v0.1.0-1328");
    let missing = |state: &Path| unfinished(state).map(|unfinished| unfinished.missing);
    assert_eq!(unfinished(state).unwrap().tag, "v0.1.0-1328");
    assert_eq!(missing(state).unwrap(), ["latch", "gog", "messages"]);
    // Cut off in its browser download, the installer's first helper: still
    // unfinished, and the engine folder it began has the next install name
    // Camoufox.
    std::fs::create_dir_all(state.join("plugins/camoufox/1.0/.download.abc")).unwrap();
    assert_eq!(missing(state).unwrap(), ["latch", "gog", "messages"]);
    assert_eq!(helpers(state), ["--browser", "camoufox"]);

    // Another Plow.app in the installer's folders: nothing, with no link too.
    let bin = home.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    latch_in(&folders[1], "Plow.app");
    assert_eq!(missing(state), None);
    std::fs::remove_dir_all(folders[1].join("Plow.app")).unwrap();
    let other = home.path().join("other-latch");
    std::fs::write(&other, "").unwrap();
    std::os::unix::fs::symlink(&other, bin.join("latch")).unwrap();
    let gog = state.join("plugins/gog").join(&crate::google::PIN.version);
    std::fs::create_dir_all(&gog).unwrap();
    std::fs::write(gog.join("gog"), "").unwrap();
    assert_eq!(missing(state), None);

    std::fs::remove_file(bin.join("latch")).unwrap();
    let legacy = latch_in(&folders[1], "Plow Latch.app");
    std::os::unix::fs::symlink(&legacy, bin.join("latch")).unwrap();
    assert_eq!(missing(state).unwrap(), ["latch", "messages"]);

    std::fs::remove_file(bin.join("latch")).unwrap();
    std::os::unix::fs::symlink(&exe, bin.join("latch")).unwrap();
    assert_eq!(missing(state).unwrap(), ["messages"]);
    let reader = crate::messages::host::reader(state);
    std::fs::create_dir_all(reader.parent().unwrap()).unwrap();
    std::fs::write(&reader, "").unwrap();
    assert_eq!(missing(state), None);

    // Installed alone, latch has no helpers to lack.
    let alone = World::new();
    std::fs::create_dir_all(alone.state.path.join("plugins")).unwrap();
    std::fs::write(alone.state.path.join("plugins/client-only"), "").unwrap();
    assert_eq!(missing(&alone.state.path), None);
}

/// A state folder no installer has run on yet, as an app copied from the
/// disk image starts with, gets the installer's default engine; once one
/// has, the engines it holds are kept, and none if the owner has none.
#[test]
fn the_installed_engines_are_the_ones_kept_up_to_date() {
    let world = World::new();
    let state = &world.state.path;
    assert!(helpers(state).is_empty());
    std::fs::create_dir_all(state.join("plugins/gog")).unwrap();
    assert_eq!(helpers(state), ["--no-browser"]);
    std::fs::create_dir_all(state.join("plugins/cft")).unwrap();
    assert_eq!(helpers(state), ["--browser", "chrome"]);
    std::fs::create_dir_all(state.join("plugins/camoufox")).unwrap();
    assert_eq!(
        helpers(state),
        ["--browser", "chrome", "--browser", "camoufox"]
    );
}

/// A machine installed with `--client-only` is updated the same way: latch
/// alone, whatever else is in its state folder.
#[tokio::test]
async fn a_client_only_install_is_updated_client_only() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let state = &world.state.path;
    std::fs::create_dir_all(state.join("plugins/cft")).unwrap();
    std::fs::write(state.join("plugins/client-only"), "").unwrap();
    update(&world.state, &world.source(), Some(1327), None, None, false)
        .await
        .unwrap();
    let arguments = world.arguments().expect("install-binary.sh ran");
    assert_eq!(arguments[2..4], ["--non-interactive", "--client-only"]);
    assert_eq!(arguments.len(), 5, "{arguments:?}");
}

/// An agent updates its own computer, where latch is installed alone; on a
/// host it gets `owner_only`. The owner's login updates either.
#[tokio::test]
async fn an_agent_updates_only_its_own_client_only_computer() {
    let login = |world: &World, kind: &str| {
        let peer = crate::plow::Peer {
            key: "a".repeat(64),
            kind: kind.into(),
            name: "research-agent".into(),
            relay_url: None,
            last_seen_at: None,
            online: None,
            this_machine: false,
        };
        let api_url = "http://127.0.0.1:9".to_string();
        let config = crate::state::Config { api_url, peer };
        world.state.create().unwrap();
        world.state.save_config(&config).unwrap();
    };
    let client_only = |world: &World| {
        std::fs::create_dir_all(world.state.path.join("plugins")).unwrap();
        std::fs::write(world.state.path.join("plugins/client-only"), "").unwrap();
    };

    let host = World::new();
    login(&host, "agent");
    let failure = may_update(&host.state, &[]).unwrap_err();
    assert_eq!(failure.code, "owner_only", "{failure:?}");
    assert!(failure.message.contains("--client-only"), "{failure:?}");
    login(&host, "device");
    may_update(&host.state, &[]).unwrap();

    let own = World::new();
    own.latest(&own.release(1328));
    login(&own, "agent");
    client_only(&own);
    may_update(&own.state, &[]).unwrap();
    let answer = update(&own.state, &own.source(), Some(1327), None, None, false)
        .await
        .unwrap();
    assert_eq!(answer["updated"], true, "{answer}");
    let arguments = own.arguments().expect("install-binary.sh ran");
    assert_eq!(arguments[2..4], ["--non-interactive", "--client-only"]);
}

#[tokio::test]
async fn a_look_finds_a_newer_build_for_status_and_the_dashboard() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let state = &world.state.path;
    assert_eq!(
        status_of(&Checked::load(state), Some(1327)),
        Status {
            available: false,
            build: None,
            checked_at: None
        }
    );
    look(&world.source(), state).await.unwrap();
    let checked = Checked::load(state);
    let status = status_of(&checked, Some(1327));
    assert!(status.available && status.build == Some(1328), "{status:?}");
    assert!(status.checked_at.is_some());
    assert_eq!(
        available_line(&checked, 1327).as_deref(),
        Some("Build 1328 is available. Run `latch update`.")
    );
    assert_eq!(available_line(&checked, 1328), None);
    assert!(!status_of(&checked, Some(1328)).available);
    // A local build is never behind.
    assert!(!status_of(&checked, None).available);
}

/// Looks are a day apart, whether the last one worked or not; one that
/// failed keeps what the last one that worked found.
#[tokio::test]
async fn a_failed_look_keeps_what_was_found_and_the_next_is_a_day_later() {
    let world = World::new();
    let release = world.release(1328);
    world.latest(&release);
    let state = &world.state.path;
    assert_eq!(Checked::load(state).due(), None);
    look(&world.source(), state).await.unwrap();
    let found = Checked::load(state);
    let day = SignedDuration::from_hours(24);
    assert_eq!(found.attempted_at, found.checked_at);
    assert_eq!(found.due(), Some(found.attempted_at.unwrap() + day));

    // Offline: nothing answers there.
    let offline = Source {
        url: "http://127.0.0.1:9/latch-cli".into(),
        ..world.source()
    };
    assert_eq!(
        look(&offline, state).await.unwrap_err().code,
        "releases_unreachable"
    );
    let checked = Checked::load(state);
    assert_eq!(checked.latest, Some(release));
    assert_eq!(checked.checked_at, found.checked_at);
    assert!(checked.attempted_at > found.attempted_at);
    assert_eq!(checked.due(), Some(checked.attempted_at.unwrap() + day));
    assert!(status_of(&checked, Some(1327)).available);
}

#[test]
fn a_terminal_hears_of_a_newer_build_once_a_day() {
    let now = Timestamp::now();
    let mut checked = Checked {
        latest: Some(Release::named("v0.1.0-1328").unwrap()),
        ..Checked::default()
    };
    assert_eq!(
        notice_line(&checked, 1327, now).as_deref(),
        Some("latch: build 1328 is available; run `latch update` to install it")
    );
    assert_eq!(notice_line(&checked, 1328, now), None);
    checked.noticed_at = Some(now - SignedDuration::from_hours(23));
    assert_eq!(notice_line(&checked, 1327, now), None);
    checked.noticed_at = Some(now - SignedDuration::from_hours(25));
    assert!(notice_line(&checked, 1327, now).is_some());
}

/// A bundle signed by anyone but Plow is refused before it is installed:
/// here, signed ad hoc, as a re-signed or rebuilt app would be.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_app_not_signed_by_plow_is_refused() {
    let world = World::new();
    let app = world.dir.path().join("Plow.app");
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::copy("/usr/bin/true", macos.join("latch")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>co.plow.latch.cli</string>
<key>CFBundleExecutable</key><string>latch</string>
</dict></plist>
"#,
    )
    .unwrap();
    let signed = std::process::Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&app)
        .status()
        .unwrap();
    assert!(signed.success());
    let failure = APP_SIGNER.check(&app).await.unwrap_err();
    assert_eq!(failure.code, "bad_app_signature", "{}", failure.message);
    assert!(
        failure
            .message
            .contains("is not co.plow.latch.cli signed by team 3559PD337Z, intact"),
        "{}",
        failure.message
    );
}

/// A signature check that never answers ends the update instead of holding
/// it, and the app waiting on it, forever.
#[tokio::test]
async fn a_check_that_never_answers_times_out() {
    let started = std::time::Instant::now();
    let failure = tool("sleep", &["30".as_ref()], Duration::from_millis(200))
        .await
        .unwrap_err();
    assert_eq!(failure.code, "timed_out", "{}", failure.message);
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// `cli`, released from this world's server: release 15 at its own paths,
/// signed with this world's key. Its install.sh writes down its arguments,
/// shell and own path, and puts build 15 in ~/.local/bin.
fn cli(world: &World, mut cli: clis::Cli) -> clis::Cli {
    cli.source.url = world.server.url.clone();
    cli.source.key = world.key.public();
    let name = cli.source.program;
    let tag = format!("{}v0.1.0-15", if name == "plow" { "plow-" } else { "" });
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" \"$SHELL\" \"$0\" > \"$HOME/{name}-installer\"\n\
         mkdir -p \"$HOME/.local/bin\"\n\
         printf '#!/bin/sh\\necho \"{name} 0.1.0 (15)\"\\n' > \"$HOME/.local/bin/{name}\"\n\
         chmod 755 \"$HOME/.local/bin/{name}\"\n"
    );
    let sums = format!("{}  install.sh\n", to_hex(&Sha256::digest(&script)));
    let comment = format!("{name} {tag}");
    let folder = format!("{}/{tag}", cli.folder);
    world.put(&format!("{folder}/install.sh"), script.into_bytes());
    world.put_sums(&folder, sums, &comment);
    let latest = format!("{{\"tag\":\"{tag}\"}}").into_bytes();
    world.put(
        &format!("{folder}/latest.json.minisig"),
        world.key.sign(&latest, &comment),
    );
    world.put(cli.latest, latest);
    cli
}

/// A missing program is installed by its release's own installer, which
/// is never asked to run plow's setup; an older one is updated by its own
/// `update`, or its installer when it has none; a current one is kept.
#[tokio::test]
async fn the_clis_are_installed_and_updated_from_their_signed_releases() {
    let world = World::new();
    let home = world.dir.path().join("home");
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&home).unwrap();
    let plow = cli(&world, clis::Cli::plow());
    let answer = plow.ensure(&world.state, &home).await.unwrap();
    assert_eq!(answer, json!({"name": "plow", "build": 15}));
    let arguments = std::fs::read_to_string(home.join("plow-installer")).unwrap();
    // No setup, and no shell whose profile plow's installer would edit;
    // the script itself is staged in the given home, not the system's temp.
    let (arguments, script) = arguments.trim_end().rsplit_once('\n').unwrap();
    assert_eq!(arguments, "plow-v0.1.0-15\n--no-setup\n/bin/sh");
    assert!(Path::new(script).starts_with(&home), "{script}");

    // kitchen 14, whose `update` takes it to 15.
    let kitchen = cli(&world, clis::Cli::kitchen());
    let script = "#!/bin/sh\ncase \"$1\" in --version) echo \"kitchen 0.1.0 ($(cat \"$0.build\"))\" ;; update) echo 15 > \"$0.build\" ;; esac\n";
    write_executable(&bin.join("kitchen"), script);
    std::fs::write(bin.join("kitchen.build"), "14").unwrap();
    let answer = kitchen.ensure(&world.state, &home).await.unwrap();
    assert_eq!(answer["build"], 15);
    assert!(!home.join("kitchen-installer").exists());

    // Each installed plow: an older one, numbered or from before plow
    // numbered its builds, is installed over; a current or local one is kept.
    let marker = home.join("plow-installer");
    std::fs::remove_file(&marker).unwrap();
    for (version, expected, installs) in [
        ("0.1.0 (14): commit 1a2b", json!(15), true),
        ("0.1.0 (15): commit 1a2b", json!(15), false),
        ("0.1.0 (commit 1a2b)", json!(15), true),
        ("0.1.0 (commit 1a2b, local build)", Value::Null, false),
    ] {
        let reply = json!({ "version": version });
        std::fs::write(bin.join("plow"), format!("#!/bin/sh\necho '{reply}'\n")).unwrap();
        let answer = plow.ensure(&world.state, &home).await.unwrap();
        assert_eq!(answer["build"], expected, "{version}");
        assert_eq!(marker.exists(), installs, "{version}");
        if installs {
            std::fs::remove_file(&marker).unwrap();
        }
    }
}

fn write_executable(path: &Path, script: &str) {
    std::fs::write(path, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(path, mode).unwrap();
}

/// The retired Python kitchen, a link into its `claude-kitchen` uv tool,
/// which says no build: Kitchen's installer takes its place, and the tool
/// is left as it was.
#[tokio::test]
async fn the_retired_python_kitchen_is_replaced_by_kitchen() {
    let world = World::new();
    let home = world.dir.path().join("home");
    let tool = home.join(".local/share/uv/tools/claude-kitchen/bin");
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&tool).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let python = "#!/bin/sh\necho 'kitchen: error: invalid choice' >&2; exit 2\n";
    write_executable(&tool.join("kitchen"), python);
    std::os::unix::fs::symlink(tool.join("kitchen"), bin.join("kitchen")).unwrap();

    let kitchen = cli(&world, clis::Cli::kitchen());
    let answer = kitchen.ensure(&world.state, &home).await.unwrap();
    assert_eq!(answer, json!({"name": "kitchen", "build": 15}));
    assert!(
        !std::fs::symlink_metadata(bin.join("kitchen"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(tool.join("kitchen")).unwrap(),
        python
    );
}

/// A missing tmux is the pinned archive's, and only that archive's; one on
/// PATH stays the owner's.
#[tokio::test]
async fn a_missing_tmux_is_the_pinned_build() {
    let world = World::new();
    let home = world.dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    write_executable(&world.dir.path().join("tmux"), "#!/bin/sh\necho pinned\n");
    let archive = world.dir.path().join("tmux.tar.gz");
    let tar = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(world.dir.path())
        .arg("tmux")
        .status();
    assert!(tar.unwrap().success());
    let bytes = std::fs::read(&archive).unwrap();
    let sha256 = to_hex(&Sha256::digest(&bytes));
    world.put("tmux.tar.gz", bytes);
    let url = format!("{}/tmux.tar.gz", world.server.url);
    let installed = home.join(".local/bin/tmux");

    let owners = world.dir.path().as_os_str();
    clis::tmux((&url, &sha256), &home, owners).await.unwrap();
    assert!(!installed.exists());

    let failure = clis::tmux((&url, "another"), &home, "".as_ref()).await;
    assert_eq!(failure.unwrap_err().code, "bad_download");
    assert!(!installed.exists());

    // The owner's file there, though it can't run, is never replaced.
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::write(&installed, "the owner's").unwrap();
    let failure = clis::tmux((&url, &sha256), &home, "".as_ref()).await;
    assert_eq!(failure.unwrap_err().code, "update_io");
    assert_eq!(std::fs::read(&installed).unwrap(), b"the owner's");
    std::fs::remove_file(&installed).unwrap();

    let answer = clis::tmux((&url, &sha256), &home, "".as_ref()).await;
    assert_eq!(answer.unwrap(), json!({"name": "tmux"}));
    let ran = std::process::Command::new(&installed).output().unwrap();
    assert_eq!(ran.stdout, b"pinned\n");
}

/// Claude Code's own installer runs when there is none or only one too old
/// for kitchen; one that leaves it so is a failure.
#[tokio::test]
async fn claude_code_is_installed_when_missing_or_too_old() {
    let world = World::new();
    let home = world.dir.path().join("home");
    let owners = world.dir.path().join("owners");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&owners).unwrap();
    let claude = |version: &str| format!("#!/bin/sh\necho '{version} (Claude Code)'\n");
    let installs = |version: &str| {
        let script = format!(
            "[[ -n $BASH_VERSION ]] && mkdir -p ~/.local/bin && echo \"{}\" > ~/.local/bin/claude && chmod 755 ~/.local/bin/claude\n",
            claude(version)
        );
        let sha256 = to_hex(&Sha256::digest(script.as_bytes()));
        world.put("claude.sh", script.into_bytes());
        sha256
    };
    let url = format!("{}/claude.sh", world.server.url);
    let installed = home.join(".local/bin/claude");
    // The owner's, on PATH; what the installer leaves; whether it runs, and works.
    for (found, leaves, runs, works) in [
        (Some("2.1.337"), "2.1.355", false, true),
        (Some("2.2.0"), "2.1.355", false, true),
        (Some("2.1.99"), "2.1.355", true, true),
        (None, "2.1.355", true, true),
        (None, "2.1.336", true, false),
    ] {
        let _ = std::fs::remove_file(&installed);
        let _ = std::fs::remove_file(owners.join("claude"));
        if let Some(version) = found {
            write_executable(&owners.join("claude"), &claude(version));
        }
        let sha256 = installs(leaves);
        let answer = clis::claude(&world.state, (&url, &sha256), &home, owners.as_os_str()).await;
        assert_eq!(installed.exists(), runs, "{found:?}");
        match works {
            true => assert_eq!(answer.unwrap(), json!({"name": "claude"})),
            false => assert_eq!(answer.unwrap_err().code, "install_failed"),
        }
    }
    // An installer that isn't the one reviewed never runs.
    let _ = std::fs::remove_file(&installed);
    installs("2.1.355");
    let answer = clis::claude(&world.state, (&url, "another"), &home, "".as_ref()).await;
    assert_eq!(answer.unwrap_err().code, "bad_download");
    assert!(!installed.exists());
}

/// What a team lacks is said in the order it's fixed: the tools, a Claude
/// Code that is new enough and runs, then its sign-in.
#[tokio::test]
async fn what_a_team_lacks_is_said_in_order() {
    let world = World::new();
    let bin = world.dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let missing = || clis::missing(world.dir.path(), bin.as_os_str());
    for tool in ["kitchen", "plow", "tmux"] {
        assert_eq!(missing().await, Some("tools"));
        write_executable(&bin.join(tool), "#!/bin/sh\n");
    }
    assert_eq!(missing().await, Some("claude"));
    for (version, status, lacks) in [
        (
            "echo 2.1.336; exit 0",
            r#"echo '{"loggedIn":true}'"#,
            Some("claude"),
        ),
        (
            "echo 2.1.337; exit 1",
            r#"echo '{"loggedIn":true}'"#,
            Some("claude"),
        ),
        (
            "echo 2.1.337; exit 0",
            r#"echo '{"loggedIn":false}'; exit 1"#,
            Some("claude_sign_in"),
        ),
        ("echo 2.1.337; exit 0", r#"echo '{"loggedIn":true}'"#, None),
    ] {
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then {version}; fi\n[ \"$*\" = 'auth status' ] || exit 2\n{status}\n"
        );
        write_executable(&bin.join("claude"), &script);
        assert_eq!(missing().await, lacks, "{script}");
    }
}

/// An install.sh its release's signed SHA256SUMS lists with another digest,
/// or leaves out, never runs.
#[tokio::test]
async fn an_unverified_installer_never_runs() {
    let world = World::new();
    let home = world.dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let plow = cli(&world, clis::Cli::plow());
    let digest = to_hex(&Sha256::digest(b"another installer"));
    for (file, expected) in [("install.sh", "bad_download"), ("other.sh", "bad_release")] {
        let sums = format!("{digest}  {file}\n");
        world.put_sums("releases/plow-v0.1.0-15", sums, "plow plow-v0.1.0-15");
        let failure = plow.ensure(&world.state, &home).await.unwrap_err();
        assert_eq!(failure.code, expected, "{}", failure.message);
        assert!(!home.join("plow-installer").exists());
    }
}

#[tokio::test]
async fn a_download_of_known_size_shows_how_far_it_has_got() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/latch.tar.gz", listener.local_addr().unwrap());
    let (go, wait) = std::sync::mpsc::channel::<()>();
    // Sends half the file, then the rest once the test has looked.
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
        stream
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 8\r\nconnection: close\r\n\r\nhalf")
            .unwrap();
        wait.recv().unwrap();
        stream.write_all(b"rest").unwrap();
    });
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.dev/tests");
    std::fs::create_dir_all(&parent).unwrap();
    let folder = tempfile::tempdir_in(parent).unwrap();
    let [part, headers] =
        ["download.part", "download.headers"].map(|name| folder.path().join(name));
    // A link where the headers go is replaced, never written through.
    let linked = folder.path().join("linked");
    std::fs::write(&linked, "kept").unwrap();
    std::os::unix::fs::symlink(&linked, &headers).unwrap();
    let watching = async {
        while std::fs::read(&part).unwrap_or_default() != b"half" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            std::fs::read_to_string(&headers).unwrap(),
            "content-length: 8\n"
        );
        go.send(()).unwrap();
    };
    let (bytes, ()) = tokio::time::timeout(Duration::from_secs(60), async {
        tokio::join!(fetch(&url, Some(folder.path())), watching)
    })
    .await
    .unwrap();
    assert_eq!(bytes.unwrap(), b"halfrest");
    assert!(!part.exists() && !headers.exists());
    assert_eq!(std::fs::read_to_string(&linked).unwrap(), "kept");
    server.join().unwrap();
}
