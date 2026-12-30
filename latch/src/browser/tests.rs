//! Real sessions on the host: the pinned Chrome for Testing and Camoufox, from the
//! host's browser worker, run from a logged-in desktop session; headless
//! unless built with `headed-tests` (see `HEADLESS`). It
//! needs the engine installed where `just test browser` puts it,
//! `.dev/cft-state`, or in the state directory `LATCH_CFT_STATE` names;
//! without it the test fails, saying so. On Linux the engine runs inside
//! the worker's bubblewrap, and the tests are built only with
//! `linux-browser-tests`, which `just test` on Linux builds with.
//!
//! `LATCH_BROWSER_EVIDENCE=DIR` also keeps the screenshot there.

#[cfg(target_os = "macos")]
use std::ffi::{c_char, c_int};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::host::{self, Browsers};
use super::profile;
use crate::failure::Failure;

/// The engines the conformance checks run on, each its own test:
/// `browser::tests::cft::NAME`, and `browser::tests::camoufox::NAME` on
/// both platforms (and the same under `fills` and `steps`).
///
/// The checks after `mac:` are tagged `mac` (`cft::mac::NAME`): what macOS
/// can answer differently from Linux (its sandbox, files, processes,
/// screen). On macOS, `just test` runs only tagged tests on an engine Linux
/// also runs; Linux runs them all. A browser test built only on macOS goes
/// in a `mod mac` too, or nothing runs it.
macro_rules! conformance {
    ($($check:ident),* $(,)? $(; mac: $($mac:ident),* $(,)?)?) => {
        mod cft {
            $(#[tokio::test]
            async fn $check() {
                super::$check("cft").await
            })*
            $(mod mac {
                $(#[tokio::test]
                async fn $mac() {
                    super::super::$mac("cft").await
                })*
            })?
        }
        mod camoufox {
            $(#[tokio::test]
            async fn $check() {
                super::$check("camoufox").await
            })*
            $(mod mac {
                $(#[tokio::test]
                async fn $mac() {
                    super::super::$mac("camoufox").await
                })*
            })?
        }
    };
}
mod egress;
mod fills;
mod gated;
mod goals;
mod handoff;
mod shop;
mod steps;
use super::session::Session;

/// The caller every host-level test calls as.
const CALLER: &str = "test-caller";

/// What a sandboxed `cat` or `ls` of a hidden path says: Seatbelt refuses
/// it; Linux's bubblewrap leaves the path out.
const HIDDEN: &str = if cfg!(target_os = "macos") {
    "Operation not permitted"
} else {
    "No such file or directory"
};

/// The engine runs with no window, so a test run never puts a browser over
/// the owner's screen. `just test-headed` (the `headed-tests` feature) runs
/// the same tests headed, with a real window behind the owner's.
const HEADLESS: bool = !cfg!(feature = "headed-tests");

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// macOS: 1 if the process is inside a Seatbelt sandbox (with no
    /// operation named), 0 if not.
    fn sandbox_check(pid: libc::pid_t, operation: *const c_char, kind: c_int, ...) -> c_int;
}

#[cfg(target_os = "macos")]
fn sandboxed(pid: u32) -> bool {
    // SAFETY: no operation or filter arguments; reads the pid's sandbox state.
    unsafe { sandbox_check(pid as libc::pid_t, std::ptr::null(), 0) == 1 }
}

/// Linux: the user namespace process `pid` is in, and its seccomp mode
/// (2: a filter is on).
#[cfg(target_os = "linux")]
fn confinement(pid: u32) -> (String, String) {
    let namespace = fs::read_link(format!("/proc/{pid}/ns/user"))
        .map(|link| link.display().to_string())
        .unwrap_or_default();
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let seccomp = status
        .lines()
        .find_map(|line| line.strip_prefix("Seccomp:"))
        .unwrap_or_default()
        .trim()
        .to_string();
    (namespace, seccomp)
}

struct Process {
    pid: u32,
    pgid: u32,
    args: String,
}

fn processes() -> Vec<Process> {
    let out = Command::new("/bin/ps")
        .args(["-Aww", "-o", "pid=,pgid=,args="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let pgid = fields.next()?.parse().ok()?;
            Some(Process {
                pid,
                pgid,
                args: fields.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

fn profile_arg(engine: &str, data: &Path) -> String {
    if engine == "camoufox" {
        format!("-profile {}", data.display())
    } else {
        format!("--user-data-dir={}", data.display())
    }
}

/// The engine's pid as the host sees it. On Linux the worker reports its
/// pid inside the worker's bubblewrap, so it is found by its profile
/// argument instead.
fn host_pid(pid: u32, profile_arg: &str) -> u32 {
    if cfg!(target_os = "macos") {
        return pid;
    }
    processes()
        .into_iter()
        .find(|p| p.args.contains(profile_arg) && !p.args.contains("--type="))
        .unwrap_or_else(|| panic!("no browser process with {profile_arg}"))
        .pid
}

/// The names of process `pid`'s environment variables (`args`: its
/// arguments, which ps prints the environment after on macOS).
fn environment(pid: u32, args: &str) -> Vec<String> {
    let text = if cfg!(target_os = "macos") {
        let with_env = Command::new("/bin/ps")
            .args(["-wwE", "-o", "command=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let with_env = String::from_utf8_lossy(&with_env.stdout).into_owned();
        with_env.trim().strip_prefix(args).unwrap().to_string()
    } else {
        String::from_utf8_lossy(&fs::read(format!("/proc/{pid}/environ")).unwrap())
            .replace('\0', " ")
    };
    text.split(' ')
        .filter_map(|v| v.split_once('='))
        .map(|v| v.0.to_string())
        .filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
        .collect()
}

/// How many TCP listeners `exec` sees on this machine, and which of
/// `pids` hold one: from exec's lsof on macOS; on Linux from exec's
/// `/proc/net`, matched to the sockets each pid holds.
fn tcp_listeners(state: &Path, area: &Path, pids: &[u32]) -> (usize, Vec<u32>) {
    if cfg!(target_os = "macos") {
        let (_, listening) = exec(state, area, "lsof -nP -iTCP -sTCP:LISTEN -F p");
        let listeners: Vec<u32> = listening
            .lines()
            .filter_map(|line| line.strip_prefix('p')?.parse().ok())
            .collect();
        let held = pids
            .iter()
            .copied()
            .filter(|p| listeners.contains(p))
            .collect();
        return (listeners.len(), held);
    }
    let (_, tables) = exec(state, area, "cat /proc/net/tcp /proc/net/tcp6");
    // Each socket's line: state (0A: listening) is the 4th field, its inode the 10th.
    let listening: Vec<String> = tables
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|fields| fields.len() > 9 && fields[3] == "0A")
        .map(|fields| format!("socket:[{}]", fields[9]))
        .collect();
    let held = pids
        .iter()
        .copied()
        .filter(|pid| {
            fs::read_dir(format!("/proc/{pid}/fd"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|fd| fs::read_link(fd.path()).ok())
                .any(|link| listening.contains(&link.display().to_string()))
        })
        .collect();
    (listening.len(), held)
}

/// The parent of process `pid`.
fn helper_of(pid: u32) -> u32 {
    let out = Command::new("/bin/ps")
        .args(["-o", "ppid=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

/// Serves `pages` (path, HTML) on 127.0.0.1 for as long as the test runs;
/// returns the port. Each connection gets its own thread: a browser opens
/// connections it may not use at once.
fn serve(pages: Vec<(String, Vec<u8>)>) -> u16 {
    serve_delayed(pages, Duration::ZERO)
}

/// Keeps the response open after its scripts can run, to exercise loading
/// while subframes attach, including when their responses are slow too.
fn serve_delayed(pages: Vec<(String, Vec<u8>)>, delay: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let pages = Arc::new(pages);
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            let pages = pages.clone();
            std::thread::spawn(move || {
                let mut request = [0u8; 4096];
                let n = socket.read(&mut request).unwrap_or(0);
                let line = String::from_utf8_lossy(&request[..n]);
                let path = line.split(' ').nth(1).unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                let found = pages.iter().find(|(p, _)| p == path);
                let (status, body) = match found {
                    Some((_, body)) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b""[..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes());
                let (start, end) = body.split_at(body.len().saturating_sub(1));
                let _ = socket.write_all(start);
                std::thread::sleep(delay);
                let _ = socket.write_all(end);
            });
        }
    });
    port
}

/// A local page on 127.0.0.1.
fn local_page() -> String {
    let page = b"<!doctype html><title>latch local page</title>\
        <body style=\"margin:0;background:#1d6f42;color:#fff;font:48px sans-serif\">\
        <h1 style=\"margin:40px\">latch browser: local page</h1></body>";
    format!(
        "http://127.0.0.1:{}/",
        serve(vec![("/".into(), page.to_vec())])
    )
}

/// The test site in `tests/browser-site`, on two origins: 127.0.0.1 for
/// the pages, localhost (another site) for the cross-site frame. Returns
/// the frames page's URL.
fn test_site() -> String {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser-site");
    let pages = || {
        fs::read_dir(&folder)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let name = format!("/{}", path.file_name().unwrap().to_string_lossy());
                (name, fs::read(path).unwrap())
            })
            .collect::<Vec<_>>()
    };
    let pages_port = serve(pages());
    let cross_port = serve(pages());
    format!("http://127.0.0.1:{pages_port}/frames.html?cross={cross_port}")
}

/// The latch binary cargo builds beside this test binary.
fn latch() -> PathBuf {
    let deps = std::env::current_exe().unwrap();
    deps.parent().unwrap().parent().unwrap().join("latch")
}

/// Runs `sh -c script` as the host's `exec` does: a sandboxed exec worker
/// with one area, the state directory denied.
fn exec(state: &Path, area: &Path, script: &str) -> (bool, String) {
    let tmp = tempfile::tempdir_in(area).unwrap();
    let mut child = Command::new(latch())
        .args(["worker", "--network", "--area"])
        .arg(area)
        .arg("--denied")
        .arg(state)
        .arg("--tmpdir")
        .arg(tmp.path())
        .args(["exec", "--", "/bin/sh", "-c", script])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HOME", area)
        .current_dir(area)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let header = br#"{"secret_env":{},"error_token":"browser-probe"}"#;
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&(header.len() as u32).to_be_bytes())
        .unwrap();
    input.write_all(header).unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

/// A new, empty state directory, in a folder of its own.
fn empty_state() -> (tempfile::TempDir, PathBuf) {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.dev/tests");
    fs::create_dir_all(&parent).unwrap();
    let dir = tempfile::tempdir_in(parent).unwrap();
    let state = dir.path().join("state");
    fs::create_dir(&state).unwrap();
    (dir, state)
}

#[test]
fn exec_probe_can_reach_its_loopback_fixture() {
    let (dir, state) = empty_state();
    let area = dir.path().join("area");
    fs::create_dir(&area).unwrap();
    let port = serve(vec![("/".into(), b"loopback exec probe".to_vec())]);
    let (ok, output) = exec(
        &state,
        &area,
        &format!("curl -fsS --max-time 5 http://127.0.0.1:{port}/"),
    );
    assert!(ok && output == "loopback exec probe", "{output}");
}

conformance!(
    frames_that_come_and_go_while_a_page_loads_break_no_call,
    a_frames_target_under_a_parent_page_layer_is_refused,
    an_element_keeps_its_ref_when_the_page_adds_one_before_it,
    a_late_popup_is_followed_before_the_next_step,
    one_sessions_wait_does_not_hold_the_browser_for_another,
    a_call_longer_than_the_idle_timeout_does_not_end_its_session,
    close_answers_at_once_while_a_call_holds_the_session,
    a_browser_that_leaves_calls_unanswered_is_closed,
    a_dialog_that_opens_between_calls_is_refused_at_once,
    typing_that_opens_a_dialog_returns_without_waiting_on_the_page,
    type_goes_into_an_editable_combobox_and_not_a_button_like_one,
    a_dialog_in_one_session_does_not_hold_another_sessions_download,
    ;
    mac:
    the_engine_runs_from_the_host_with_its_own_sandbox_and_leaves_nothing,
    the_core_reads_frames_and_acts_by_ref_with_trusted_input,
    file_choosers_follow_the_handoff,
    eval_upload_and_download_move_values_and_files,
    sessions_keep_their_callers_profile_and_share_nothing_with_anothers,
    a_busy_browser_dies_with_its_host,
    an_answer_shows_the_screen_and_observe_all_every_element,
    a_passkey_request_settles_in_the_page_and_raises_no_sheet,
    a_popup_that_asks_for_a_passkey_as_it_loads_raises_no_sheet,
);

/// At most this many tests drive a real engine at once: two engines' worth
/// of browsers, all at once, starve each other and time out.
const ENGINES_AT_ONCE: usize = 6;
static RUNNING: std::sync::Mutex<usize> = std::sync::Mutex::new(0);
static FREED: std::sync::Condvar = std::sync::Condvar::new();

/// A test's folder, and its turn at the engines, both given back on drop.
struct TestDir {
    dir: tempfile::TempDir,
    _turn: Turn,
}

impl std::ops::Deref for TestDir {
    type Target = tempfile::TempDir;
    fn deref(&self) -> &Self::Target {
        &self.dir
    }
}

/// A test that ends with a browser still running in its folder lets that
/// browser write there after the folder is gone: the test must close its
/// sessions first. A test already failing is not checked again.
impl Drop for TestDir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let out = Command::new("ps")
            .args(["-axww", "-o", "command="])
            .output()
            .unwrap();
        // By its unique name: processes see the folder by another spelling.
        let folder = self
            .dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let left: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|line| line.contains(&folder))
            .map(|line| line.chars().take(160).collect())
            .collect();
        assert!(
            left.is_empty(),
            "still running in the test's folder (close its sessions first): {left:#?}"
        );
    }
}

/// `n` of the `ENGINES_AT_ONCE` places.
struct Turn(usize);

impl Turn {
    fn wait(n: usize) -> Turn {
        let mut running = RUNNING.lock().unwrap();
        while *running + n > ENGINES_AT_ONCE {
            running = FREED.wait(running).unwrap();
        }
        *running += n;
        Turn(n)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap() -= self.0;
        FREED.notify_all();
    }
}

/// A fresh state directory for one test, sharing only the installed
/// plugins, and a folder to share with `exec`. `engine` must be installed
/// (see the top of this file). Waits for its turn at the engines
/// (`ENGINES_AT_ONCE`).
fn test_state(engine: &str) -> (TestDir, PathBuf, PathBuf) {
    test_state_taking(engine, 1)
}

/// `test_state` for a test whose page keeps the browser busy (frames
/// coming and going all the time): it runs with no other engine test.
fn test_state_alone(engine: &str) -> (TestDir, PathBuf, PathBuf) {
    test_state_taking(engine, ENGINES_AT_ONCE)
}

fn test_state_taking(engine: &str, places: usize) -> (TestDir, PathBuf, PathBuf) {
    let installed = std::env::var_os("LATCH_CFT_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.dev/cft-state"));
    let (version, engine_folder) = match engine {
        "camoufox" => (
            &super::engine::CAMOUFOX.version,
            super::engine::CAMOUFOX.folder(&installed),
        ),
        _ => (
            &super::engine::CFT.version,
            super::engine::CFT.folder(&installed),
        ),
    };
    assert!(
        engine_folder.join("manifest.json").is_file(),
        "{engine} {version} is not installed at {}: run `just test browser` \
         (or install-binary.sh --state-dir into LATCH_CFT_STATE)",
        engine_folder.display()
    );
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.dev/tests");
    fs::create_dir_all(&parent).unwrap();
    let dir = TestDir {
        _turn: Turn::wait(places),
        dir: tempfile::tempdir_in(parent).unwrap(),
    };
    let state = dir.path().join("state");
    let area = dir.path().join("area");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&area).unwrap();
    // This test's own state directory, sharing only the installed plugins.
    let plugins = installed.canonicalize().unwrap().join("plugins");
    std::os::unix::fs::symlink(&plugins, state.join("plugins")).unwrap();
    // The test sites are on 127.0.0.1 and localhost.
    fs::write(state.join("host.json"), r#"{"allow_local_browsing": true}"#).unwrap();
    (dir, state, area)
}

async fn the_engine_runs_from_the_host_with_its_own_sandbox_and_leaves_nothing(engine_name: &str) {
    let (dir, state, area) = test_state(engine_name);

    let mut session = Session::start_with(
        &latch(),
        &state,
        engine_name,
        Duration::from_secs(120),
        HEADLESS,
    )
    .await
    .unwrap();
    println!("ready: {}", session.ready);
    let profile = session.profile();
    let data = profile.join("data").canonicalize().unwrap();
    let cft = engine_name != "camoufox";
    let pipe = if cft {
        "--remote-debugging-pipe"
    } else {
        "-juggler-pipe"
    };
    let profile_arg = profile_arg(engine_name, &data);
    let browser = host_pid(session.ready["pid"].as_u64().unwrap() as u32, &profile_arg);
    let scratch = session.scratch().canonicalize().unwrap();
    // Firefox may create an empty cache folder in its private HOME. The
    // pinned build must come from the plugin, never a second download.
    let cache = scratch.join(".cache/camoufox");
    if cache.exists() {
        assert!(fs::read_dir(cache).unwrap().next().is_none());
    }

    let url = local_page();
    let page = session
        .call(json!({"op": "open", "url": url}))
        .await
        .unwrap()
        .result;
    println!("open: {}", page["title"]);
    assert_eq!(page["title"], "latch local page");

    // Every engine process is in the browser's own process group, and
    // Camoufox's helper in one of its own.
    let all = processes();
    let mut engine: Vec<&Process> = all.iter().filter(|p| p.pgid == browser).collect();
    let main = *engine.iter().find(|p| p.pid == browser).unwrap();
    #[cfg(target_os = "macos")]
    {
        println!(
            "browser {}: sandboxed by Seatbelt: {}",
            main.pid,
            sandboxed(main.pid)
        );
        assert!(
            !sandboxed(main.pid),
            "the engine runs outside latch's Seatbelt"
        );
    }
    #[cfg(target_os = "linux")]
    let main_confinement = {
        let ours = confinement(std::process::id());
        let theirs = confinement(main.pid);
        println!(
            "browser {}: user namespace {}, seccomp {}; this test's {}",
            main.pid, theirs.0, theirs.1, ours.0
        );
        assert!(
            theirs.0 != ours.0 && theirs.1 == "2",
            "the engine runs inside latch's bubblewrap, with its filter on"
        );
        theirs
    };
    assert!(main.args.contains(pipe), "{}", main.args);
    assert!(main.args.contains(&profile_arg), "{}", main.args);
    // Its environment: only a plain PATH, and variables naming the scratch
    // folder or the engine's own settings.
    let names = environment(browser, &main.args);
    println!("engine environment: {names:?}");
    if cft {
        assert_eq!(names, ["BREAKPAD_DUMP_LOCATION", "HOME", "PATH", "TMPDIR"]);
    } else {
        let allowed = [
            "CAMOU_CONFIG_1",
            #[cfg(target_os = "linux")]
            "FONTCONFIG_PATH",
            "HOME",
            "MOZ_CRASHREPORTER_DISABLE",
            "MOZ_DISABLE_AUTO_SAFE_MODE",
            "MOZ_DISABLE_SAFE_MODE_KEY",
            "PATH",
            "TMPDIR",
        ];
        assert!(
            names.iter().all(|n| allowed.contains(&n.as_str())),
            "{names:?}"
        );
        for needed in [
            "CAMOU_CONFIG_1",
            "HOME",
            "MOZ_DISABLE_AUTO_SAFE_MODE",
            "MOZ_DISABLE_SAFE_MODE_KEY",
        ] {
            assert!(names.iter().any(|n| n == needed), "{needed}: {names:?}");
        }
        #[cfg(target_os = "linux")]
        {
            let env = fs::read(format!("/proc/{browser}/environ")).unwrap();
            let fontconfig = super::engine::CAMOUFOX
                .folder(&state.canonicalize().unwrap())
                .join("camoufox/fontconfig")
                .join(&super::engine::CAMOUFOX.fingerprint_os);
            assert!(fontconfig.join("fonts.conf").is_file());
            let fonts = format!("FONTCONFIG_PATH={}", fontconfig.display());
            assert!(
                env.split(|byte| *byte == 0)
                    .any(|entry| entry == fonts.as_bytes())
            );
        }
        // The helper, the engine's parent, gets the same few.
        let helper = all.iter().find(|p| p.pid == helper_of(browser)).unwrap();
        assert!(
            helper
                .args
                .contains(&scratch.join("helper.mjs").display().to_string())
        );
        engine.push(helper);
    }
    let mut helpers = 0;
    for p in engine.iter().filter(|p| p.pid != browser) {
        if cft {
            let kind = p
                .args
                .split(' ')
                .find_map(|arg| arg.strip_prefix("--type="))
                .unwrap_or("?");
            #[cfg(target_os = "macos")]
            {
                let client = p.args.contains("--seatbelt-client=");
                println!(
                    "helper {} --type={kind}: --seatbelt-client {client}, sandboxed by Seatbelt: {}",
                    p.pid,
                    sandboxed(p.pid)
                );
                if kind == "renderer" {
                    helpers += 1;
                    assert!(
                        client && sandboxed(p.pid),
                        "Chrome's sandbox holds the renderer"
                    );
                }
            }
            // Chrome's own namespace sandbox, nested in latch's; where the
            // host cannot run it, latch's seccomp alone.
            #[cfg(target_os = "linux")]
            {
                let (namespace, seccomp) = confinement(p.pid);
                println!(
                    "helper {} --type={kind}: user namespace {namespace}, seccomp {seccomp}",
                    p.pid
                );
                if kind == "renderer" {
                    helpers += 1;
                    if crate::sandbox::page_isolation_off() {
                        assert_eq!(seccomp, "2", "latch's sandbox holds the renderer");
                    } else {
                        assert!(
                            namespace != main_confinement.0 && seccomp == "2",
                            "Chrome's sandbox holds the renderer"
                        );
                    }
                }
            }
        } else {
            // Firefox's web content processes: `plugin-container … tab`.
            #[cfg(target_os = "macos")]
            {
                let content = p.args.contains("plugin-container") && p.args.ends_with(" tab");
                println!(
                    "process {}: web content {content}, sandboxed by Seatbelt: {}: {}",
                    p.pid,
                    sandboxed(p.pid),
                    p.args.split(" ").last().unwrap_or_default()
                );
                if content {
                    helpers += 1;
                    assert!(sandboxed(p.pid), "Firefox's sandbox holds web content");
                }
            }
            #[cfg(target_os = "linux")]
            if p.args.contains("-contentproc") && p.args.contains(" tab") {
                let (namespace, seccomp) = confinement(p.pid);
                println!(
                    "Firefox content {}: user namespace {namespace}, seccomp {seccomp}",
                    p.pid
                );
                helpers += 1;
                assert!(
                    namespace != main_confinement.0 && seccomp == "2",
                    "Firefox's sandbox holds web content"
                );
            }
        }
    }
    assert!(helpers > 0, "a web content process is running");
    // Chrome without its sandbox only where the host cannot run it.
    let unsandboxed = cft && crate::sandbox::page_isolation_off();
    assert_eq!(
        main.args.contains("--no-sandbox"),
        unsandboxed,
        "{}",
        main.args
    );
    let refused: &[&str] = if unsandboxed {
        &["--remote-debugging-port", "--single-process"]
    } else if cft {
        &[
            "--no-sandbox",
            "--remote-debugging-port",
            "--single-process",
        ]
    } else {
        &[
            "-start-debugger-server",
            "-marionette",
            "--remote-debugging-port",
        ]
    };
    for p in &engine {
        for off in refused {
            assert!(!p.args.contains(off), "{} has {off}", p.pid);
        }
    }
    // Headless only when the host asks for it.
    let headless_arg = if cft { "--headless" } else { "-headless" };
    assert_eq!(main.args.contains(headless_arg), HEADLESS, "{}", main.args);

    // No engine process listens on TCP, seen from inside exec, and exec
    // can read neither the profile nor anything else of the state folder.
    let pids: Vec<u32> = engine.iter().map(|p| p.pid).collect();
    let (listeners, held) = tcp_listeners(&state, &area, &pids);
    println!("exec: {listeners} TCP listeners; engine pids among them: {held:?}");
    assert!(listeners > 0, "exec sees other processes' listeners");
    assert!(held.is_empty());
    // A file the engine keeps in the profile: Chrome's preferences, or
    // whichever Firefox wrote first.
    let preferences = if cft {
        data.join("Default/Preferences")
    } else {
        fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_file())
            .unwrap()
    };
    for script in [
        format!("cat '{}'", preferences.display()),
        format!("ls '{}'", data.display()),
        format!(
            "ls '{}'",
            state.canonicalize().unwrap().join("browser").display()
        ),
    ] {
        let (ok, text) = exec(&state, &area, &script);
        println!("exec: {script}: {}", text.trim());
        assert!(!ok && text.contains(HIDDEN), "{script}: {text}");
    }

    // Password saving and autofill are off (Camoufox ships with them off).
    if cft {
        let settings: serde_json::Value =
            serde_json::from_slice(&fs::read(&preferences).unwrap()).unwrap();
        println!(
            "profile: credentials_enable_service {}, autofill.profile_enabled {}",
            settings["credentials_enable_service"], settings["autofill"]["profile_enabled"]
        );
        assert_eq!(settings["credentials_enable_service"], false);
        assert_eq!(settings["autofill"]["profile_enabled"], false);
    }

    let shot = session.call(json!({"op": "screenshot"})).await.unwrap();
    let (meta, png) = (shot.result, shot.bytes.unwrap());
    println!("screenshot: {meta}");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(meta["size"].as_u64().unwrap() as usize, png.len());
    assert!(meta["width"].as_u64().unwrap() > 0 && meta["height"].as_u64().unwrap() > 0);
    let shot = std::env::var_os("LATCH_BROWSER_EVIDENCE")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.path().to_path_buf())
        .join("local-page.png");
    fs::write(&shot, &png).unwrap();
    println!("screenshot written to {}", shot.display());

    let closed = session.close().await.unwrap();
    println!("close: {closed}");
    assert_eq!(closed["closed"], true);
    // The browser's process group is gone when close answers. Chrome's
    // crash handlers leave the group as they start and end on their own
    // once the browser has, later on a busy machine: they get a while.
    let left = |in_group: bool| -> Vec<String> {
        processes()
            .into_iter()
            .filter(|p| {
                (p.pgid == browser || engine.iter().any(|e| e.pid == p.pid)) == in_group
                    && (in_group
                        || p.args.contains(&data.display().to_string())
                        || p.args.contains(&scratch.display().to_string()))
            })
            .map(|p| format!("{} {}", p.pid, p.args))
            .collect()
    };
    let grouped = left(true);
    println!("processes left in the browser's group: {}", grouped.len());
    assert!(grouped.is_empty(), "{grouped:#?}");
    let waited = std::time::Instant::now();
    let mut outside = left(false);
    while !outside.is_empty() && waited.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        outside = left(false);
    }
    println!(
        "processes left outside it after {:?}: {}",
        waited.elapsed(),
        outside.len()
    );
    assert!(outside.is_empty(), "{outside:#?}");
    // The scratch folder goes with the runtime; the profile stays.
    println!(
        "after close: scratch exists {}, profile exists {}",
        scratch.exists(),
        profile.exists()
    );
    assert!(!scratch.exists() && profile.is_dir());
}

/// A headed runtime's display is `:N`, which every libxcb resolves (Ubuntu
/// 24.04's can't parse a socket file's path), and only a client showing the
/// runtime's cookie gets in, though anything on the host's network can
/// reach `:N`'s abstract socket. Each try is X11's connection setup on that
/// socket, the one libxcb tries first.
#[cfg(target_os = "linux")]
#[test]
fn a_private_display_is_reached_as_its_number_and_only_with_its_cookie() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixStream};

    let display = super::display::Display::start().unwrap();
    let env: std::collections::HashMap<_, _> = display.env().into_iter().collect();
    let number = env["DISPLAY"]
        .strip_prefix(':')
        .expect("DISPLAY is :N")
        .to_string();
    let entry = fs::read(&env["XAUTHORITY"]).unwrap();
    let cookie = &entry[entry.len() - 16..];
    // X11's connection setup, little-endian: the server's first byte is 1
    // when it lets the client in.
    let setup = |name: &[u8], data: &[u8]| {
        let socket = format!("/tmp/.X11-unix/X{number}");
        let address = SocketAddr::from_abstract_name(socket.as_bytes()).unwrap();
        let mut stream = UnixStream::connect_addr(&address).unwrap();
        let padded = |bytes: &[u8]| [bytes, &vec![0; (4 - bytes.len() % 4) % 4]].concat();
        let mut request = vec![b'l', 0, 11, 0, 0, 0];
        request.extend((name.len() as u16).to_le_bytes());
        request.extend((data.len() as u16).to_le_bytes());
        request.extend([0, 0]);
        request.extend(padded(name));
        request.extend(padded(data));
        stream.write_all(&request).unwrap();
        let mut answer = [0u8; 1];
        stream.read_exact(&mut answer).unwrap();
        answer[0]
    };
    assert_eq!(
        setup(b"MIT-MAGIC-COOKIE-1", cookie),
        1,
        "the cookie gets in"
    );
    assert_eq!(setup(b"", b""), 0, "no cookie is refused");
    assert_eq!(
        setup(b"MIT-MAGIC-COOKIE-1", &[0; 16]),
        0,
        "another cookie is refused"
    );
}

/// Linux: no app is in front of an Xvfb display or a headless browser.
#[cfg(target_os = "linux")]
fn front_apps() -> std::sync::Arc<std::sync::Mutex<Vec<u32>>> {
    Default::default()
}

/// Watches the front app (by pid) every 40 ms, for as long as the test runs.
#[cfg(target_os = "macos")]
fn front_apps() -> std::sync::Arc<std::sync::Mutex<Vec<u32>>> {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        loop {
            let pid = Command::new("/bin/sh")
                .args([
                    "-c",
                    "/usr/bin/lsappinfo info \"$(/usr/bin/lsappinfo front)\"",
                ])
                .output()
                .ok()
                .and_then(|out| {
                    let text = String::from_utf8_lossy(&out.stdout).into_owned();
                    let after = text.split("pid = ").nth(1)?;
                    after.split_whitespace().next()?.parse().ok()
                });
            if let Some(pid) = pid {
                let mut seen = log.lock().unwrap();
                if seen.last() != Some(&pid) {
                    seen.push(pid);
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    });
    seen
}

/// The ref of the first element with this role and name.
fn find(result: &serde_json::Value, role: &str, name: &str) -> String {
    result["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["role"] == role && e["name"] == name)
        .unwrap_or_else(|| panic!("no {role} {name:?} in {:#}", result["elements"]))["ref"]
        .as_str()
        .unwrap()
        .to_string()
}

fn element<'a>(result: &'a serde_json::Value, reference: &str) -> &'a serde_json::Value {
    result["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["ref"] == reference)
        .unwrap()
}

/// What the test page's `#out` line says, in a `text` result.
fn out_line(result: &serde_json::Value) -> String {
    result["text"]
        .as_str()
        .unwrap()
        .lines()
        .find(|line| {
            [
                "edited",
                "typed",
                "colour",
                "agree",
                "nothing yet",
                "alert",
                "waiting",
            ]
            .iter()
            .any(|start| line.starts_with(start))
        })
        .unwrap_or_default()
        .to_string()
}

async fn the_core_reads_frames_and_acts_by_ref_with_trusted_input(engine_name: &str) {
    let (_dir, state, _area) = test_state(engine_name);
    let mut session = Session::start_with(
        &latch(),
        &state,
        engine_name,
        Duration::from_secs(120),
        HEADLESS,
    )
    .await
    .unwrap();
    // Every front app seen while the test runs: the engine must never be one.
    let engine = session.ready["pid"].as_u64().unwrap() as u32;
    let fronted = front_apps();
    let mut call = async |value: serde_json::Value| session.call(value).await.map(|r| r.result);
    let url = test_site();

    let page = call(json!({"op": "open", "url": url})).await.unwrap();
    println!("open: {} {}", page["title"], page["snapshot"]);
    assert_eq!(page["title"], "latch frames test");
    // Every frame, with its effective origin: same-origin, cross-site, and
    // a sandboxed one that is opaque.
    let frames = page["frames"].as_array().unwrap();
    println!("frames: {frames:#?}");
    let origins: Vec<&str> = frames
        .iter()
        .map(|f| f["origin"].as_str().unwrap())
        .collect();
    let pages_origin = origins[0].to_string();
    assert!(pages_origin.starts_with("http://127.0.0.1:"));
    assert_eq!(origins.iter().filter(|o| **o == pages_origin).count(), 2);
    assert!(origins.iter().any(|o| o.starts_with("http://localhost:")));
    assert!(origins.contains(&"opaque"));

    // Row text, values, and secrets listed without their value.
    let edit = find(&page, "button", "Edit");
    assert_eq!(element(&page, &edit)["row"], "Order 1001 Blue mug Edit");
    let password = find(&page, "textbox", "Password");
    assert_eq!(element(&page, &password)["secret"], true);
    assert!(element(&page, &password).get("value").is_none());
    assert!(!page.to_string().contains("made-up-secret"));
    let cross = find(&page, "button", "Cross-site button");
    assert!(
        element(&page, &cross)["frame"]
            .as_str()
            .unwrap()
            .starts_with('f')
    );

    let clicked = call(json!({"op": "act", "action": "click", "target": edit}))
        .await
        .unwrap();
    println!("click {edit}: {}", clicked["lines"]);
    assert_eq!(clicked["dispatched"], true);
    assert_eq!(
        out_line(&call(json!({"op": "text"})).await.unwrap()),
        "edited 1001, trusted true"
    );

    let name = find(&clicked, "textbox", "Name");
    let typed =
        call(json!({"op": "act", "action": "type", "target": name, "text": "Ada Lovelace"}))
            .await
            .unwrap();
    println!(
        "type {name}: {}",
        out_line(&call(json!({"op": "text"})).await.unwrap())
    );
    assert_eq!(
        out_line(&call(json!({"op": "text"})).await.unwrap()),
        "typed, trusted true"
    );
    assert_eq!(
        element(&typed, &find(&typed, "textbox", "Name"))["value"],
        "Ada Lovelace"
    );

    // A password field takes what the agent types, and still never shows it.
    let password = find(&typed, "textbox", "Password");
    let into_secret = call(json!({"op": "act", "action": "type", "target": password, "text": "x"}))
        .await
        .unwrap();
    assert!(element(&into_secret, &password).get("value").is_none());

    let colour = find(&typed, "combobox", "Colour");
    let selected = call(json!({"op": "act", "action": "select", "target": colour, "text": "Blue"}))
        .await
        .unwrap();
    println!(
        "select {colour}: {}",
        out_line(&call(json!({"op": "text"})).await.unwrap())
    );
    assert_eq!(
        out_line(&call(json!({"op": "text"})).await.unwrap()),
        "colour Blue, trusted true"
    );
    let missing = call(json!({"op": "act", "action": "select", "target": find(&selected, "combobox", "Colour"), "text": "Purple"}))
        .await
        .unwrap_err();
    assert_eq!(missing.code, "no_such_target");
    assert_eq!(missing.details["options"], json!(["Red", "Green", "Blue"]));

    let agree = find(&selected, "checkbox", "I agree");
    let checked = call(json!({"op": "act", "action": "click", "target": agree}))
        .await
        .unwrap();
    assert_eq!(
        out_line(&call(json!({"op": "text"})).await.unwrap()),
        "agree true, trusted true"
    );
    assert_eq!(
        element(&checked, &find(&checked, "checkbox", "I agree"))["checked"],
        true
    );

    // Into the cross-site and the sandboxed frame, by ref, with real clicks.
    for (button, pressed) in [
        ("Cross-site button", "cross pressed true"),
        ("Sandboxed button", "sandboxed pressed true"),
        ("Same-origin button", "same pressed true"),
    ] {
        let target = find(&checked, "button", button);
        let after = call(json!({"op": "act", "action": "click", "target": target}))
            .await
            .unwrap();
        println!(
            "click {target} ({button}): now {:?}",
            after["elements"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == pressed)
                .map(|e| &e["name"])
        );
        find(&after, "button", pressed);
    }

    // A ref from before a navigation is refused, never re-guessed.
    let observed = call(json!({"op": "observe"})).await.unwrap();
    let old_edit = find(&observed, "button", "Edit");
    let next = find(&observed, "link", "Next page");
    let moved = call(json!({"op": "act", "action": "click", "target": next}))
        .await
        .unwrap();
    assert_eq!(moved["changed"]["title"], "latch next page");
    let stale = call(json!({"op": "act", "action": "click", "target": old_edit, "snapshot": observed["snapshot"]}))
        .await
        .unwrap_err();
    println!("stale: {} {}", stale.code, stale.message);
    assert_eq!(stale.code, "stale_snapshot");
    assert!(
        stale.details["elements"].is_array(),
        "a fresh list comes with the refusal"
    );

    let back = call(json!({"op": "act", "action": "back"})).await.unwrap();
    assert_eq!(back["changed"]["title"], "latch frames test");

    // A tab latch opens is a window of its own, in the background: both
    // pages stay visible, and switching between them brings nothing forward.
    let visible = "document.visibilityState";
    let next_url = url.replace("frames.html", "next.html");
    let made = call(json!({"op": "tab", "action": "new", "url": next_url}))
        .await
        .unwrap();
    assert_eq!(made["title"], "latch next page");
    let made_tab = made["tab"].clone();
    assert_eq!(
        call(json!({"op": "eval", "script": visible}))
            .await
            .unwrap()["value"],
        "visible"
    );
    call(json!({"op": "tab", "action": "switch", "tab": "t1"}))
        .await
        .unwrap();
    assert_eq!(
        call(json!({"op": "eval", "script": visible}))
            .await
            .unwrap()["value"],
        "visible"
    );
    call(json!({"op": "tab", "action": "switch", "tab": made_tab}))
        .await
        .unwrap();
    let closed = call(json!({"op": "tab", "action": "close"})).await.unwrap();
    assert_eq!(closed["tab"], "t1");

    // Opening, reading, typing, clicking, navigating, going back and tabs
    // never bring the engine forward. (A page's own alert does: Chrome
    // raises the window it blocks, so this is checked before the alert.)
    assert!(
        !fronted.lock().unwrap().contains(&engine),
        "the engine became the front app"
    );

    // A dialog blocks the page until it is answered; a link opens a tab.
    let dialogs = call(
        json!({"op": "act", "action": "click", "target": find(&back, "link", "Dialogs and tabs")}),
    )
    .await
    .unwrap();
    // It is the click's answer, at once: nothing waits on a page the dialog
    // blocks.
    let clicking = std::time::Instant::now();
    let alerted = call(
        json!({"op": "act", "action": "click", "target": find(&dialogs, "button", "Show alert")}),
    )
    .await
    .unwrap();
    println!("alert: {} in {:?}", alerted["events"], clicking.elapsed());
    assert!(
        clicking.elapsed() < Duration::from_secs(10),
        "{:?}",
        clicking.elapsed()
    );
    assert!(
        alerted["unchanged"].is_null() && alerted["marks"].is_null(),
        "{alerted}"
    );
    assert_eq!(alerted["events"][0]["event"], "dialog");
    assert_eq!(alerted["events"][0]["message"], "Saved for order 1001");
    assert_eq!(alerted["blocked_by_dialog"], true);
    assert_eq!(
        call(json!({"op": "observe"})).await.unwrap_err().code,
        "dialog_open"
    );
    let answered = call(json!({"op": "dialog", "accept": true})).await.unwrap();
    assert_eq!(
        out_line(&call(json!({"op": "text"})).await.unwrap()),
        "alert closed"
    );

    let opened = call(json!({"op": "act", "action": "click", "target": find(&answered, "link", "Open next in a new tab")}))
        .await
        .unwrap();
    println!("new tab: {}", opened["events"]);
    // A slow browser can name the new tab only in the next answer's events.
    let new_tab = match super::steps::popup_of(&opened) {
        Some(tab) => tab,
        None => super::steps::popup_of(&call(json!({"op": "observe"})).await.unwrap()).unwrap(),
    };
    let switched = call(json!({"op": "tab", "action": "switch", "tab": new_tab}))
        .await
        .unwrap();
    assert_eq!(switched["title"], "latch next page");
    let closed = call(json!({"op": "tab", "action": "close"})).await.unwrap();
    assert_eq!(closed["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(closed["title"], "latch dialogs");

    let text = call(json!({"op": "text"})).await.unwrap();
    assert!(text["text"].as_str().unwrap().contains("alert closed"));

    drop(call);
    let closed = session.close().await.unwrap();
    assert_eq!(closed["closed"], true);
}

async fn frames_that_come_and_go_while_a_page_loads_break_no_call(engine: &str) {
    let (_dir, state, _area) = test_state_alone(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let pages_port = serve_delayed(
        vec![(
            "/churn.html".into(),
            include_bytes!("../../tests/browser-site/churn.html").to_vec(),
        )],
        Duration::from_millis(200),
    );
    let cross_port = serve_delayed(
        vec![(
            "/cross.html".into(),
            include_bytes!("../../tests/browser-site/cross.html").to_vec(),
        )],
        Duration::from_millis(200),
    );
    let url = format!("http://127.0.0.1:{pages_port}/churn.html?cross={cross_port}");
    let mut slowest = Duration::ZERO;
    for round in 0..3 {
        let mut added_on_open = 0;
        // Each load, and each reading after it, while cross-site frames
        // attach and go away underneath. The first call that fails ends
        // the test: the ones after it would only wait out their time.
        for n in 0..17 {
            let call = match n {
                0 => json!({"op": "open", "url": url}),
                _ if n % 2 == 1 => json!({"op": "observe"}),
                _ => json!({"op": "text"}),
            };
            let started = std::time::Instant::now();
            let done = session.call(call.clone()).await;
            slowest = slowest.max(started.elapsed());
            if let Err(failure) = done {
                panic!(
                    "round {round}, call {n} ({}) after {:?}: {} {}",
                    call["op"],
                    started.elapsed(),
                    failure.code,
                    failure.message
                );
            }
            if n == 0 {
                let added = session
                    .call(json!({"op": "eval", "script": "added"}))
                    .await
                    .unwrap()
                    .result;
                added_on_open = added["value"].as_u64().unwrap();
            }
        }
        let page = session
            .call(json!({"op": "eval", "script": "({state: document.readyState, added})"}))
            .await
            .unwrap()
            .result;
        println!("round {round}: {}", page["value"]);
        assert_eq!(page["value"]["state"], "complete");
        assert!(page["value"]["added"].as_u64().unwrap() > added_on_open);
    }
    println!("slowest call: {slowest:?}");
    let text = session.call(json!({"op": "text"})).await.unwrap().result;
    println!("{}", text["text"].as_str().unwrap_or_default().trim());
    session.close().await.unwrap();
}

/// Closing a session never waits on it: with a wait under way in it,
/// `close` answers at once and the session is gone, but its browser closes
/// only once the wait has answered, in full.
async fn close_answers_at_once_while_a_call_holds_the_session(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut h = Host::new(&state);
    let (id, _) = h.open(CALLER, engine, json!({"url": local_page()})).await;
    // A wait is many worker calls; the browser stays until it answers.
    let wait = json!({"text": "never on this page", "within": 4});
    let close = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let started = std::time::Instant::now();
        let mut audit = serde_json::Map::new();
        let closed = host::call(
            &h.browsers,
            CALLER.into(),
            "close",
            &id,
            &json!({}),
            None,
            &mut audit,
        )
        .await
        .unwrap()
        .0;
        (closed, started.elapsed())
    };
    let started = std::time::Instant::now();
    let ((waited, _), (closed, took)) =
        tokio::join!(run_as(&h.browsers, CALLER.into(), "wait", &id, wait), close);
    let waited_for = started.elapsed();
    println!(
        "close during a 4 s wait: {closed} after {took:?}; the wait: {waited:?} after {waited_for:?}"
    );
    assert_eq!(closed["closed"], true);
    assert!(took < Duration::from_secs(1), "close took {took:?}");
    // The wait's own answer, the condition unmet, not a browser gone.
    let waited = waited.unwrap_err();
    assert_eq!(
        (waited.code.as_str(), &waited.details["met"]),
        ("timeout", &json!(false))
    );
    assert!(waited_for >= Duration::from_secs(4), "{waited_for:?}");
    let gone = run_as(&h.browsers, CALLER.into(), "observe", &id, json!({}))
        .await
        .0;
    assert_eq!(gone.unwrap_err().code, "no_such_session");
    h.browsers.settled().await;
}

async fn a_call_longer_than_the_idle_timeout_does_not_end_its_session(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(2), HEADLESS)
            .await
            .unwrap();
    session
        .call(json!({"op": "open", "url": local_page()}))
        .await
        .unwrap();
    // One call that takes longer than the session may sit idle...
    let waited = session
        .call(json!({
            "op": "wait",
            "condition": {"kind": "text", "text": "never on this page"},
            "within_ms": 3000,
        }))
        .await
        .unwrap();
    assert_eq!(waited.result["met"], false);
    // ...and the next one, right after it, still finds the session.
    let text = session.call(json!({"op": "text"})).await.unwrap().result;
    assert!(
        text["text"].as_str().unwrap().contains("local page"),
        "{text}"
    );
    session.close().await.unwrap();
}

async fn a_browser_that_leaves_calls_unanswered_is_closed(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let scratch = tempfile::tempdir().unwrap();
    let profile = profile::make(profile::of(&state, "test", engine).unwrap()).unwrap();
    let mut command = Command::new(latch());
    command
        .arg("--state-dir")
        .arg(&state)
        .args(["browser-worker", "--engine", engine, "--profile"])
        .arg(&profile)
        .arg("--scratch")
        .arg(scratch.path())
        .args(["--call-limit", "2"])
        // As the host's runtime passes it for a test state: the page is local.
        .arg("--allow-local-browsing");
    if HEADLESS {
        command.arg("--headless");
    }
    // And where this host cannot run Chrome's own sandbox.
    if crate::sandbox::page_isolation_off() {
        command.arg("--page-isolation-off");
    }
    let mut worker = command
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .current_dir(scratch.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = worker.stdin.take().unwrap();
    let mut output = std::io::BufReader::new(worker.stdout.take().unwrap());
    let mut answer = || {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut output, &mut line).unwrap();
        serde_json::from_str::<serde_json::Value>(&line).unwrap_or_default()
    };
    // The worker makes the engine's data folder as it launches it.
    let ready = answer();
    let data = profile.join("data").canonicalize().unwrap();
    let profile_arg = profile_arg(engine, &data);
    let browser =
        host_pid(ready["ok"]["pid"].as_u64().unwrap() as u32, &profile_arg) as libc::pid_t;
    let mut call = |line: serde_json::Value| {
        writeln!(input, "{line}").unwrap();
        input.flush().unwrap();
    };
    call(json!({"op": "open", "url": local_page()}));
    assert!(answer()["ok"].is_object());

    // The browser stops answering anything.
    // SAFETY: kill sends a signal and touches no Rust memory.
    unsafe { libc::kill(browser, libc::SIGSTOP) };
    let mut codes = Vec::new();
    for _ in 0..3 {
        call(json!({"op": "observe"}));
        codes.push(answer()["error"]["code"].clone());
    }
    // SAFETY: as above.
    unsafe { libc::kill(browser, libc::SIGCONT) };
    // Two calls time out; the third finds the browser gone, and the worker
    // closes it and ends.
    assert_eq!(codes, ["timeout", "timeout", "browser_gone"]);
    drop(input);
    let ended = worker.wait().unwrap();
    assert!(ended.success(), "{ended:?}");
}

async fn a_busy_browser_dies_with_its_host(engine: &str) {
    use std::os::unix::process::CommandExt;
    let (_dir, state, _area) = test_state(engine);
    let scratch = tempfile::tempdir().unwrap();
    let profile = profile::make(profile::of(&state, "test", engine).unwrap()).unwrap();
    // The host: a shell that starts the worker as its child, as `latch
    // serve` does, says its pid, and is then killed.
    let mut host = Command::new("/bin/sh");
    host.arg("-c")
        .arg(r#"exec 3<&0; "$0" "$@" <&3 & echo "$!"; exec 3<&-; wait"#)
        .arg(latch())
        .arg("--state-dir")
        .arg(&state)
        .args(["browser-worker", "--engine", engine, "--profile"])
        .arg(&profile)
        .arg("--scratch")
        .arg(scratch.path())
        // As the host's runtime passes it for a test state: the page is local.
        .arg("--allow-local-browsing");
    if HEADLESS {
        host.arg("--headless");
    }
    // And where this host cannot run Chrome's own sandbox.
    if crate::sandbox::page_isolation_off() {
        host.arg("--page-isolation-off");
    }
    let mut host = host
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .current_dir(scratch.path())
        .process_group(0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = host.stdin.take().unwrap();
    let mut output = std::io::BufReader::new(host.stdout.take().unwrap());
    let mut answer = || {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut output, &mut line).unwrap();
        serde_json::from_str::<serde_json::Value>(&line).unwrap_or_default()
    };
    let worker = answer().as_i64().unwrap() as libc::pid_t;
    // The worker makes the engine's data folder as it launches it.
    let ready = answer();
    let data = profile.join("data").canonicalize().unwrap();
    let profile_arg = profile_arg(engine, &data);
    let browser =
        host_pid(ready["ok"]["pid"].as_u64().unwrap() as u32, &profile_arg) as libc::pid_t;
    let mut call = |line: serde_json::Value| {
        writeln!(input, "{line}").unwrap();
        input.flush().unwrap();
    };
    call(json!({"op": "open", "url": local_page()}));
    assert!(answer()["ok"].is_object());
    // A call that keeps the worker busy for half a minute.
    call(json!({"op": "wait",
                "condition": {"kind": "text", "text": "never on this page"},
                "within_ms": 30000}));
    std::thread::sleep(Duration::from_secs(1));

    // The host dies, and with it the worker's input.
    host.kill().unwrap();
    host.wait().unwrap();
    drop(input);
    std::thread::sleep(Duration::from_secs(3));
    // SAFETY: signal 0 only checks that a process exists.
    let running = |pid| unsafe { libc::kill(pid, 0) } == 0;
    let (worker_left, browser_left) = (running(worker), running(browser));
    // Unfixed, both run on until the wait ends, then close as usual.
    assert!(
        !worker_left && !browser_left,
        "worker running: {worker_left}, browser running: {browser_left}"
    );
}

/// A Camoufox on this test's own state, its scratch in the test's area,
/// at the local test page. The engine gets absolute paths, as the worker
/// gives it.
fn test_camoufox(screen: Option<super::camoufox::Screen>) -> (TestDir, super::camoufox::Camoufox) {
    let (dir, state, area) = test_state("camoufox");
    let state = state.canonicalize().unwrap();
    let scratch = area.canonicalize().unwrap();
    let profile = profile::make(profile::of(&state, "test", "camoufox").unwrap()).unwrap();
    let proxy = super::egress::Proxy::start(true).unwrap().url();
    let mut browser = super::camoufox::Camoufox::launch(
        &state, &profile, &scratch, HEADLESS, screen, None, &proxy,
    )
    .unwrap();
    super::driver::Driver::navigate(&mut browser, &local_page()).unwrap();
    (dir, browser)
}

/// The Camoufox helper gives up on a page's title after a wait of its own
/// and answers its operation without it; the title the browser never sent
/// is still a command left unanswered.
#[tokio::test]
async fn a_wait_the_camoufox_helper_gives_up_on_is_a_command_left_unanswered() {
    use super::driver::{Driver, Runtime};
    let (_dir, mut browser) = test_camoufox(None);
    let pid = browser.pid() as libc::pid_t;
    // SAFETY: kill sends a signal and touches no Rust memory.
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    // Longer than the helper waits for a title.
    browser.limit(Some(std::time::Instant::now() + Duration::from_secs(10)));
    let tabs = browser.tabs();
    let missed = browser.unanswered();
    // SAFETY: as above.
    unsafe { libc::kill(pid, libc::SIGCONT) };
    browser.limit(None);
    browser.close();
    assert_eq!(tabs.unwrap()[0].title, "");
    assert!(missed);
}

/// A Camoufox window fits the screen it opens on, whatever size the
/// profile's fingerprint gives it: macOS never delivers input aimed past
/// the screen's edge, and Camoufox's input waits for it forever.
#[tokio::test]
async fn a_camoufox_window_fits_its_screen() {
    use super::driver::Driver;
    // Smaller than any window a fingerprint gives.
    let screen = super::camoufox::Screen {
        width: 800.0,
        height: 600.0,
    };
    let (_dir, mut browser) = test_camoufox(Some(screen));
    let sizes = browser
        .eval("[outerWidth, outerHeight, document.documentElement.clientWidth]")
        .unwrap();
    browser.close();
    let size = |at: usize| sizes[at].as_f64().unwrap();
    assert!(size(0) <= 800.0 && size(1) <= 600.0, "{sizes}");
    assert!(size(2) <= 800.0, "{sizes}");
}

/// A dialog the page opens on its own, between two calls, holds the page
/// until it is answered: every call before then is refused with
/// dialog_open at once, never left waiting on the blocked page.
async fn a_dialog_that_opens_between_calls_is_refused_at_once(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    session
        .call(json!({"op": "open", "url": local_page()}))
        .await
        .unwrap();
    session
        .call(json!({"op": "eval", "script": "setTimeout(() => alert('later'), 2500); 1"}))
        .await
        .unwrap();
    // Long enough for the eval's own call to have ended first.
    tokio::time::sleep(Duration::from_millis(4500)).await;
    for op in ["observe", "observe", "observe", "text"] {
        let started = std::time::Instant::now();
        let refused = session.call(json!({"op": op})).await.err().expect(op);
        let took = started.elapsed();
        println!("{op}: {} after {took:?}", refused.code);
        assert_eq!(refused.code, "dialog_open", "{op}: {}", refused.message);
        assert!(took < Duration::from_secs(5), "{op} took {took:?}");
    }
    session
        .call(json!({"op": "dialog", "accept": true}))
        .await
        .unwrap();
    session.call(json!({"op": "observe"})).await.unwrap();
    session.close().await.unwrap();
}

async fn typing_that_opens_a_dialog_returns_without_waiting_on_the_page(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let port = serve(vec![(
        "/".into(),
        br#"<!doctype html><label>Name <input oninput="alert('typed')"></label>"#.to_vec(),
    )]);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let page = session
        .call(json!({"op": "open", "url": format!("http://127.0.0.1:{port}/")}))
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let typed = session
        .call(json!({"op": "act", "action": "type", "target": find(&page.result, "textbox", "Name"), "text": "Ada"}))
        .await;
    let took = started.elapsed();
    let typed = typed.unwrap().result;
    println!("typing: {typed} after {took:?}");
    assert_eq!(typed["blocked_by_dialog"], true);
    assert_eq!(typed["events"][0]["message"], "typed");
    assert!(took < Duration::from_secs(5), "typing took {took:?}");
    session
        .call(json!({"op": "dialog", "accept": true}))
        .await
        .unwrap();
    session.call(json!({"op": "observe"})).await.unwrap();
    session.close().await.unwrap();
}

/// An address autocomplete field is an input with role=combobox: type takes
/// it like any text field, and refuses a combobox with nothing to type into.
async fn type_goes_into_an_editable_combobox_and_not_a_button_like_one(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let port = serve(vec![(
        "/".into(),
        br#"<!doctype html>
<label>Street <input role="combobox" aria-autocomplete="list" aria-expanded="false"></label>
<div role="combobox" aria-label="Country" tabindex="0">United States</div>
<button role="combobox" aria-label="State">CA</button>"#
            .to_vec(),
    )]);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let url = format!("http://127.0.0.1:{port}/");
    let page = session
        .call(json!({"op": "open", "url": url}))
        .await
        .unwrap()
        .result;
    for (name, takes) in [("Street", true), ("Country", false), ("State", false)] {
        let target = find(&page, "combobox", name);
        let typed = session
            .call(json!({"op": "act", "action": "type", "target": target, "text": "1 Main St"}))
            .await;
        assert_eq!(
            typed.map_err(|err| err.code).err(),
            (!takes).then(|| "wrong_target".into()),
            "{name}"
        );
    }
    let script = "document.querySelector('input').value";
    let typed = session
        .call(json!({"op": "eval", "script": script}))
        .await
        .unwrap()
        .result;
    assert_eq!(typed["value"], "1 Main St");
    session.close().await.unwrap();
}

/// A download from a frame latch has not read is traced to its session
/// through each tab's frames, and a dialog in another session neither holds
/// it up nor is missed: answering it can be that session's next call.
async fn a_dialog_in_one_session_does_not_hold_another_sessions_download(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut h = Host::new(&state);
    let (a, _) = h.open(CALLER, engine, json!({"url": local_page()})).await;
    // Another caller's: one caller's profile runs one session at a time.
    let other = "another-caller";
    let (b, _) = h.open(other, engine, json!({"url": local_page()})).await;
    h.call(
        CALLER,
        "eval",
        &a,
        json!({"script": "setTimeout(() => alert('later'), 1000); 1"}),
    )
    .await
    .unwrap();
    // A frame that downloads a file and is gone again before latch hears
    // of the download: no tab holds it, so every tab is asked.
    let script = "setTimeout(() => {\n\
        const frame = document.createElement('iframe');\n\
        frame.srcdoc = `<script>const a = document.createElement('a');\n\
          a.href = URL.createObjectURL(new Blob(['x'])); a.download = 'x.txt'; a.click();\n\
        <\\/script>`;\n\
        document.body.append(frame);\n\
        setTimeout(() => frame.remove(), 800);\n\
      }, 1500); 1";
    h.call(other, "eval", &b, json!({"script": script}))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let started = std::time::Instant::now();
    let listed = h.call(other, "downloads", &b, json!({})).await;
    let took = started.elapsed();
    println!("b's downloads after {took:?}: {listed:?}");
    listed.unwrap();
    assert!(took < Duration::from_secs(5), "b's downloads took {took:?}");
    h.call(CALLER, "dialog", &a, json!({"accept": true}))
        .await
        .unwrap();
    for (caller, id) in [(CALLER, &a), (other, &b)] {
        h.call(caller, "close", id, json!({})).await.unwrap();
    }
}

async fn an_element_keeps_its_ref_when_the_page_adds_one_before_it(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let url = test_site().replace("frames.html", "renumber.html");
    let page = session
        .call(json!({"op": "open", "url": url}))
        .await
        .unwrap()
        .result;
    let (email, password) = (
        find(&page, "textbox", "Email"),
        find(&page, "textbox", "Password"),
    );
    let typed = session
        .call(json!({"op": "act", "action": "type", "target": email, "text": "ada@shop.example"}))
        .await
        .unwrap()
        .result;
    // The page put a button before the password: the password keeps its
    // ref, the button gets one no element had.
    println!(
        "refs before: {:?}; after: {}",
        (&email, &password),
        typed["elements"]
    );
    assert_eq!(find(&typed, "textbox", "Password"), password);
    let clear = find(&typed, "button", "Clear");
    assert!(![&email, &password].contains(&&clear));
    // So the ref the agent read before goes to the same field.
    session
        .call(json!({"op": "act", "action": "type", "target": password, "text": "x"}))
        .await
        .unwrap();
    let text = session
        .call(json!({"op": "eval", "script": "document.querySelector('[name=password]').value"}))
        .await
        .unwrap()
        .result;
    assert_eq!(text["value"], "x");
    session.close().await.unwrap();
}

async fn a_frames_target_under_a_parent_page_layer_is_refused(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let url = test_site().replace("frames.html", "overlay.html");
    let page = session
        .call(json!({"op": "open", "url": url}))
        .await
        .unwrap()
        .result;
    for button in ["Same-origin button", "Cross-site button"] {
        let target = find(&page, "button", button);
        let refused = session
            .call(json!({"op": "act", "action": "click", "target": target, "snapshot": page["snapshot"]}))
            .await
            .err()
            .expect("the click is refused");
        println!("{button}: {} {}", refused.code, refused.details["reason"]);
        assert_eq!(
            (refused.code.as_str(), &refused.details["reason"]),
            ("covered_target", &json!("covered"))
        );
    }
    let text = session.call(json!({"op": "text"})).await.unwrap().result;
    assert!(
        text["text"].as_str().unwrap().contains("layer clicks: 0"),
        "{}",
        text["text"]
    );
    session.close().await.unwrap();
}

/// A page's script that asks for a passkey, then to make one as a site
/// enrolling a passkey does (a resident key), then any credential at all,
/// one after the other: its promise gives each answer (`credential`, or the
/// error's name) and how long they took.
const ASKS_FOR_PASSKEYS: &str = "(() => {\n\
    const started = performance.now();\n\
    const answer = (asked) => asked.then((c) => (c ? 'credential' : 'none'), (e) => e.name);\n\
    const challenge = new Uint8Array(32);\n\
    const make = (residentKey) => answer(navigator.credentials.create({publicKey: {\n\
      challenge, timeout: 60000, rp: {name: 'latch test'},\n\
      user: {id: new Uint8Array(16), name: 'ada', displayName: 'Ada'},\n\
      pubKeyCredParams: [{type: 'public-key', alg: -7}],\n\
      authenticatorSelection: {residentKey, userVerification: 'discouraged'}}}));\n\
    return answer(navigator.credentials.get({publicKey: {challenge, timeout: 60000}}))\n\
      .then((get) => make('required').then((resident) => make('discouraged')\n\
        .then((any) => ({get, resident, any, ms: performance.now() - started}))));\n\
  })()";

/// A page that asks for a passkey, or to make one, is answered inside the
/// browser, never by the OS's passkey sheet, which no session call can
/// reach: each request fails at once, so no passkey is made that would be
/// gone with the session's browser, and the site falls back to its
/// password or code.
async fn a_passkey_request_settles_in_the_page_and_raises_no_sheet(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    // A passkey's site is a name, never an IP address.
    let url = local_page().replace("127.0.0.1", "localhost");
    session
        .call(json!({"op": "open", "url": url}))
        .await
        .unwrap();
    let evaluated = session
        .call(json!({"op": "eval", "script": ASKS_FOR_PASSKEYS}))
        .await
        .unwrap()
        .result;
    let answers = &evaluated["value"];
    println!("{engine} passkey requests: {answers}");
    for asked in ["get", "resident", "any"] {
        assert_eq!(answers[asked], "NotAllowedError", "{asked}: {answers}");
    }
    assert!(answers["ms"].as_f64().unwrap() < 5000.0, "{answers}");
    session.close().await.unwrap();
}

/// The same in a popup whose page asks as it loads, before latch has
/// adopted it as a tab.
async fn a_popup_that_asks_for_a_passkey_as_it_loads_raises_no_sheet(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let popup = format!(
        "<!doctype html><title>passkey popup</title><h1>asking</h1><script>\
        {ASKS_FOR_PASSKEYS}.then(({{get, resident, any}}) => {{\
          document.querySelector('h1').textContent =\
            `answered get ${{get}}, resident ${{resident}}, any ${{any}}`;\
        }});</script>"
    );
    let opener = b"<!doctype html><title>opener</title>\
        <button onclick=\"window.open('popup')\">Sign in</button>";
    let port = serve(vec![
        ("/".into(), opener.to_vec()),
        ("/popup".into(), popup.into_bytes()),
    ]);
    // A passkey's site is a name, never an IP address.
    let url = format!("http://localhost:{port}/");
    let mut h = Host::new(&state);
    let (id, page) = h.open(CALLER, engine, json!({"url": url})).await;
    let button = find(&page, "button", "Sign in");
    let clicked = h
        .call(CALLER, "do", &id, act(&format!("click {button}")))
        .await
        .unwrap();
    assert_eq!(
        clicked["trail"][0]["followed"], "t2",
        "{}",
        clicked["trail"]
    );
    let mut text = String::new();
    for _ in 0..25 {
        text = h.call(CALLER, "text", &id, json!({})).await.unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string();
        if !text.contains("asking") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!("{engine} passkey popup: {text}");
    h.call(CALLER, "close", &id, json!({})).await.unwrap();
    assert!(
        text.contains(
            "answered get NotAllowedError, resident NotAllowedError, any NotAllowedError"
        ),
        "{text}"
    );
}

async fn file_choosers_follow_the_handoff(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let html = br#"<!doctype html><button onclick="
        document.querySelector('input')?.remove();
        const input = document.createElement('input');
        input.type = 'file';
        input.hidden = true;
        input.onchange = () => parent.postMessage(input.files[0].name, '*');
        document.body.append(input);
        input.click()">Choose</button>"#;
    let child = serve(vec![("/".into(), html.to_vec())]);
    let wrapper = format!(
        r#"<!doctype html>
        <script>onmessage = e => document.title = e.data</script>
        <iframe src="http://localhost:{child}/"></iframe>"#
    );
    let port = serve(vec![("/".into(), wrapper.into_bytes())]);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let page = session
        .call(json!({"op": "open", "url": format!("http://127.0.0.1:{port}/")}))
        .await
        .unwrap()
        .result;
    let click = json!({"op": "act", "action": "click", "target": find(&page, "button", "Choose")});
    let chosen = session.call(click.clone()).await.unwrap().result;
    assert_eq!(chosen["events"][0]["event"], "file_chooser");
    fn file_ref(page: &serde_json::Value) -> &serde_json::Value {
        let input = page["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["file"] == true && e["hidden"] == true)
            .unwrap();
        &input["ref"]
    }
    let target = file_ref(&chosen);
    let uploaded = session
        .call_with(
            json!({"op": "upload", "target": target, "name": "example.txt", "size": 1}),
            Some(&super::runtime::upload_file(b"x")),
        )
        .await
        .unwrap()
        .result;

    assert_eq!(uploaded["changed"]["title"], "example.txt");
    session.call(json!({"op": "front"})).await.unwrap();
    session.call(json!({"op": "forget"})).await.unwrap();
    session.call(json!({"op": "observe"})).await.unwrap();
    let resumed = session.call(click.clone()).await.unwrap().result;
    assert_eq!(resumed["events"][0]["event"], "file_chooser");

    // Simulate the owner's click directly through the worker during handoff.
    session.call(json!({"op": "front"})).await.unwrap();
    let owner = session.call(click).await.unwrap().result;
    assert_ne!(file_ref(&owner), file_ref(&resumed));
    assert!(owner["events"].is_null(), "{owner}");
    session.close().await.unwrap();
}

async fn eval_upload_and_download_move_values_and_files(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let mut session =
        Session::start_with(&latch(), &state, engine, Duration::from_secs(120), HEADLESS)
            .await
            .unwrap();
    let url = test_site().replace("frames.html", "files.html");
    let page = session
        .call(json!({"op": "open", "url": url}))
        .await
        .unwrap()
        .result;

    // The agent's script runs in the page's own world: it sees the page's
    // globals, may patch them, and its JSON value comes back.
    let script = "window.seen = []; const real = window.fetch;\n\
        window.fetch = (...a) => { seen.push(String(a[0])); return real(...a); };\n\
        fetch('report.csv').then(r => r.text()).then(t => ({title: document.title, fetched: seen, lines: t.trim().split('\\n').length}))";
    let evaluated = session
        .call(json!({"op": "eval", "script": script}))
        .await
        .unwrap()
        .result;
    println!("eval: {}", evaluated["value"]);
    assert_eq!(
        evaluated["value"],
        json!({"title": "latch files test", "fetched": ["report.csv"], "lines": 3})
    );
    let thrown = session
        .call(json!({"op": "eval", "script": "null.x"}))
        .await
        .err()
        .unwrap();
    assert_eq!(thrown.code, "eval_failed");

    // An upload: the page itself hashes the file it was given.
    let attach = find(&page, "button", "Attachment");
    let bytes = b"made-up notes for the upload test\n".repeat(100);
    let sha256 = crate::state::to_hex(&<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    let uploaded = session
        .call_with(
            json!({"op": "upload", "target": attach, "name": "notes.txt", "size": bytes.len()}),
            Some(&super::runtime::upload_file(&bytes)),
        )
        .await
        .unwrap()
        .result;
    assert_eq!(uploaded["dispatched"], true);
    let text = session.call(json!({"op": "text"})).await.unwrap().result;
    let line = format!("uploaded notes.txt {} bytes sha256 {sha256}", bytes.len());
    println!(
        "page says: {}",
        text["text"]
            .as_str()
            .unwrap()
            .lines()
            .find(|l| l.starts_with("uploaded"))
            .unwrap_or("")
    );
    assert!(
        text["text"].as_str().unwrap().contains(&line),
        "{}",
        text["text"]
    );

    // A download is a handle, then a file with the server's bytes.
    let link = find(&uploaded, "link", "Download the report");
    let started = std::time::Instant::now();
    let clicked = session
        .call(json!({"op": "act", "action": "click", "target": link}))
        .await
        .unwrap()
        .result;
    println!(
        "click events after {:?}: {}",
        started.elapsed(),
        clicked["events"]
    );
    // A download is no page load to wait out.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(clicked["events"][0]["event"], "download");
    let got = session
        .call(json!({"op": "download_get", "download": "d1"}))
        .await
        .unwrap();
    let served =
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser-site/report.csv"))
            .unwrap();
    assert_eq!(got.result["name"], "report.csv");
    assert_eq!(got.bytes.unwrap(), served);
    let listed = session
        .call(json!({"op": "downloads"}))
        .await
        .unwrap()
        .result;
    println!("downloads: {}", listed["downloads"]);
    assert_eq!(listed["downloads"][0]["state"], "completed");
    let missing = session
        .call(json!({"op": "download_get", "download": "d9"}))
        .await
        .err()
        .unwrap();
    assert_eq!(missing.code, "no_such_download");
    session.close().await.unwrap();
}

/// Commands through the host's own path, each audit record kept.
struct Host {
    browsers: Browsers,
    audits: Vec<serde_json::Value>,
}

impl Host {
    fn new(state: &Path) -> Host {
        let mut browsers = Browsers::new(
            state.to_path_buf(),
            crate::vault::host::Vault::new(state.to_path_buf()),
            HEADLESS,
        );
        browsers.test = Some((latch(), Vec::new()));
        browsers.provider = Some(Arc::new(Calm));
        Host {
            browsers,
            audits: Vec::new(),
        }
    }

    /// `command` as `caller`, on session `name` (for `open`, its engine).
    async fn call(
        &mut self,
        caller: &str,
        command: &str,
        name: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, Failure> {
        let (result, audit) = run_as(&self.browsers, caller.into(), command, name, args).await;
        self.audits.push(audit);
        result
    }

    /// `open` as `caller` on `engine`: the new session's id, and the page.
    async fn open(
        &mut self,
        caller: &str,
        engine: &str,
        args: serde_json::Value,
    ) -> (String, serde_json::Value) {
        let name = super::engine::named(engine);
        let page = self.call(caller, "open", name, args).await.unwrap();
        (page["session"].as_str().unwrap().to_string(), page)
    }
}

/// A browser call on a host with no engine installed downloads nothing,
/// and its error names the command the host's owner installs one with.
/// Each open runs on the engine it names, never another, and a launch
/// that fails leaves no profile behind.
#[tokio::test]
async fn with_no_engine_a_call_names_the_owners_setup_and_downloads_nothing() {
    let (_dir, state) = empty_state();
    let mut h = Host::new(&state);
    let failure = h
        .call(
            CALLER,
            "open",
            "chrome",
            json!({"url": "https://example.com/"}),
        )
        .await
        .unwrap_err();
    assert_eq!(failure.code, "engine_not_installed", "{failure:?}");
    assert_eq!(
        failure.details["setup"],
        "latch browser setup --engine chrome"
    );
    let fox = h
        .call(
            CALLER,
            "open",
            "camoufox",
            json!({"url": "https://example.com/"}),
        )
        .await
        .unwrap_err();
    println!("camoufox with no engine: {} {}", fox.code, fox.details);
    assert_eq!(fox.code, "engine_not_installed", "{fox:?}");
    assert_eq!(
        fox.details["setup"],
        "latch browser setup --engine camoufox"
    );
    // An open that names no engine says so too, and names the setup.
    let unnamed = h
        .call(CALLER, "open", "", json!({"url": "https://example.com/"}))
        .await
        .unwrap_err();
    assert_eq!(unnamed.code, "engine_not_installed", "{unnamed:?}");
    assert_eq!(unnamed.details["setup"], "latch browser setup");
    let other = h
        .call(CALLER, "open", "firefox", json!({}))
        .await
        .unwrap_err();
    assert_eq!(other.code, "bad_arguments");
    assert!(!state.join("plugins").exists());
    // The engine is checked before a profile is made: no launch got that far.
    println!(
        "profiles folder after the failed launches: exists {}",
        profile::root(&state).exists()
    );
    assert!(!profile::root(&state).exists());
}

/// Safari is the owner's one app: a host runs one session on it at a time,
/// whoever opens it, so no two sessions can take the same window.
#[tokio::test]
async fn a_host_runs_one_safari_session_whoever_opens_it() {
    let (dir, state) = empty_state();
    gated::access(&state, true);
    let worker = safari_worker(dir.path());
    let mut h = Host::new(&state);
    h.browsers.test = Some((worker, Vec::new()));
    let (first, _) = h.open(CALLER, "safari", json!({})).await;
    let refused = h
        .call("another-caller", "open", "safari", json!({}))
        .await
        .unwrap_err();
    println!("a second Safari open: {} {}", refused.code, refused.message);
    assert_eq!(refused.code, "profile_in_use");
    h.call(CALLER, "close", &first, json!({})).await.unwrap();
    let (second, _) = h.open("another-caller", "safari", json!({})).await;
    h.call("another-caller", "close", &second, json!({}))
        .await
        .unwrap();
}

/// `host::call`, and after a `close`, until the browser it closes is gone:
/// a close answers at once, and a test that ended before its browser did
/// would leave it running in the test's folder.
pub(super) async fn host_call(
    browsers: &Browsers,
    caller: host::Caller<'_>,
    command: &str,
    name: &str,
    args: &serde_json::Value,
    input: Option<&std::fs::File>,
    audit: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(serde_json::Value, Option<Vec<u8>>), Failure> {
    let result = host::call(browsers, caller, command, name, args, input, audit).await;
    if command == "close" {
        browsers.settled().await;
    }
    result
}

/// One command as the host runs it, and its audit record.
async fn run_as(
    browsers: &Browsers,
    caller: host::Caller<'_>,
    command: &str,
    name: &str,
    args: serde_json::Value,
) -> (Result<serde_json::Value, Failure>, serde_json::Value) {
    let mut audit = serde_json::Map::new();
    let result = host_call(browsers, caller, command, name, &args, None, &mut audit)
        .await
        .map(|(result, _)| result);
    (result, serde_json::Value::Object(audit))
}

/// `act ACTION [REF] [TEXT]`, with a check after ` -> `, as the client
/// compiles it: a plan of one literal step.
fn act(line: &str) -> serde_json::Value {
    let (head, check) = match line.split_once(" -> ") {
        Some((head, check)) => (head, Some(super::plan::Check::parse(check).unwrap())),
        None => (line, None),
    };
    let mut words = head.splitn(3, ' ').map(str::to_string);
    let action =
        <crate::cli::ActAction as clap::ValueEnum>::from_str(&words.next().unwrap(), true).unwrap();
    let literal =
        super::client::act_literal(Some(action), None, words.next(), words.next()).unwrap();
    let step = super::plan::Step {
        literal: Some(literal),
        check,
        ..Default::default()
    };
    json!({
        "request": format!("r{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff),
        "plan": super::plan::Plan { steps: vec![step], ..Default::default() },
        "act": true,
    })
}

/// A decision model that finds nothing risky: these tests are about
/// sessions, not confirmations.
struct Calm;

impl crate::model::Provider for Calm {
    fn ask<'a>(
        &'a self,
        _: &'a serde_json::Value,
        questions: &'a [crate::model::Question],
    ) -> crate::model::Asked<'a> {
        let answers = questions
            .iter()
            .map(|question| match question.id.as_str() {
                "risky" => (question.id.clone(), crate::model::Answer::Yes(0.02)),
                id => panic!("the calm model has no answer for {id}"),
            })
            .collect();
        let meta = crate::model::CallMeta {
            provider: "calm",
            model: "calm-1".into(),
            request_id: None,
            latency_ms: 0,
            cost: None,
            exchange: None,
        };
        Box::pin(async move { Ok((answers, meta)) })
    }
}

async fn a_late_popup_is_followed_before_the_next_step(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request);
                std::thread::sleep(Duration::from_millis(1200));
                let body = "<!doctype html><title>late popup</title><h1>Popup arrived</h1>\
                    <button onclick=\"document.querySelector('h1').textContent = 'Continued'\">Continue</button>";
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    // Starve the page's event loop while its popup timer is due. A wait
    // on the host's clock can end before the page has run that timer.
    let page = format!(
        r#"<!doctype html><title>opener</title><button>Open popup</button>
        <script>
        document.querySelector('button').onclick = () => {{
          setTimeout(() => {{
            const until = performance.now() + 750;
            while (performance.now() < until) {{}}
          }}, 100);
          setTimeout(() => window.open('http://127.0.0.1:{port}/'), 250);
        }};
        </script>"#
    );
    let url = format!(
        "http://127.0.0.1:{}/",
        serve(vec![("/".into(), page.into_bytes())])
    );
    let mut h = Host::new(&state);
    let (id, page) = h.open(CALLER, engine, json!({"url": url})).await;
    let link = find(&page, "button", "Open popup");
    let clicked = h
        .call(CALLER, "do", &id, act(&format!("click {link}")))
        .await
        .unwrap();
    let seen = h.call(CALLER, "observe", &id, json!({})).await.unwrap();
    println!(
        "popup action: {}; observed tab {}, title {}",
        clicked["trail"], seen["tab"], seen["title"]
    );
    let next = find(&seen, "button", "Continue");
    let started = std::time::Instant::now();
    h.call(CALLER, "do", &id, act(&format!("click {next}")))
        .await
        .unwrap();
    let elapsed = started.elapsed();
    let continued = h.call(CALLER, "text", &id, json!({})).await.unwrap();
    h.call(CALLER, "close", &id, json!({})).await.unwrap();
    println!(
        "late popup: trail {}, page {}; second action {elapsed:?}: {}",
        clicked["trail"], seen["title"], continued["text"]
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "second action took {elapsed:?}"
    );
    assert!(continued["text"].as_str().unwrap().contains("Continued"));
    assert_eq!(clicked["trail"][0]["followed"], "t2");
    assert_eq!(seen["tab"], "t2");
    assert_eq!(seen["title"], "late popup");
}

/// Each open is a session in a browser of its own, on its caller's own
/// profile: no cookie, tab, download or dialog crosses to another caller's
/// session. The profile runs one session at a time, and stays when its
/// session closes and when the host stops: the caller's next session has
/// its cookies, storage and fingerprint, and none of its tabs.
async fn sessions_keep_their_callers_profile_and_share_nothing_with_anothers(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let base = test_site()
        .split("/frames.html")
        .next()
        .unwrap()
        .to_string();
    let mut h = Host::new(&state);
    let other = "another-caller";
    let fronted = front_apps();

    // Two callers open sessions: two browsers, two profiles.
    let (a, page_a) = h
        .open(
            CALLER,
            engine,
            json!({"url": format!("{base}/alert.html"), "task": "task-a"}),
        )
        .await;
    let (b, _) = h
        .open(other, engine, json!({"url": format!("{base}/files.html")}))
        .await;
    let named = super::engine::named(engine);
    println!("open answers engine {}", page_a["engine"]);
    assert_eq!(page_a["engine"], named);
    println!(
        "ids: {} chars and {} chars, distinct: {}",
        a.len(),
        b.len(),
        a != b
    );
    assert_ne!(a, b);
    for id in [&a, &b] {
        assert_eq!(id.len(), 33, "s and 128 bits in hex");
    }
    let entry_a = h.browsers.session(&a, CALLER).await.unwrap();
    let entry_b = h.browsers.session(&b, other).await.unwrap();
    let browser_a = entry_a.runtime.ready["pid"].as_u64().unwrap() as u32;
    let (profile_a, profile_b) = (entry_a.runtime.profile(), entry_b.runtime.profile());
    println!(
        "browser pids {browser_a} and {}; profiles {} and {}",
        entry_b.runtime.ready["pid"],
        profile_a.display(),
        profile_b.display()
    );
    // Inside Linux's sandbox each browser has the same pid in a namespace
    // of its own: the runtimes and profiles tell them apart.
    assert!(!Arc::ptr_eq(&entry_a.runtime, &entry_b.runtime));
    assert_ne!(profile_a, profile_b);
    assert!(profile_a.is_dir() && profile_b.is_dir());

    // A cookie one session sets on the site, the other, on the same site,
    // never sees.
    let set = h
        .call(
            CALLER,
            "eval",
            &a,
            json!({"script": "document.cookie = 'signed_in=yes; max-age=3600; path=/'; \
                localStorage.setItem('kept', 'yes'); document.cookie"}),
        )
        .await
        .unwrap();
    assert!(set["value"].as_str().unwrap().contains("signed_in=yes"));
    let cookie = h
        .call(other, "eval", &b, json!({"script": "document.cookie"}))
        .await
        .unwrap();
    println!("cookie seen in the other session: {cookie}");
    assert!(!cookie["value"].as_str().unwrap().contains("signed_in"));

    // Two downloads at once with the same file name, each its own session's.
    let twin = |file: &str| format!("{base}/twin-download.html?file={file}");
    let mut links = Vec::new();
    for (caller, id, file) in [
        (CALLER, &a, "report.csv"),
        (other, &b, "invoice-2026-09.csv"),
    ] {
        h.call(
            caller,
            "tab",
            id,
            json!({"action": "new", "url": twin(file)}),
        )
        .await
        .unwrap();
        let page = h.call(caller, "observe", id, json!({})).await.unwrap();
        links.push(find(&page, "link", "Download the statement"));
    }
    let (got_a, got_b) = tokio::join!(
        run_as(
            &h.browsers,
            CALLER.into(),
            "do",
            &a,
            act(&format!("click {}", links[0]))
        ),
        run_as(
            &h.browsers,
            other.into(),
            "do",
            &b,
            act(&format!("click {}", links[1]))
        ),
    );
    got_a.0.unwrap();
    got_b.0.unwrap();
    let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser-site");
    for (caller, id, file) in [
        (CALLER, &a, "report.csv"),
        (other, &b, "invoice-2026-09.csv"),
    ] {
        let mut audit = serde_json::Map::new();
        let (got, bytes) = host_call(
            &h.browsers,
            caller.into(),
            "download_get",
            id,
            &json!({"download": "d1"}),
            None,
            &mut audit,
        )
        .await
        .unwrap();
        let listed = h.call(caller, "downloads", id, json!({})).await.unwrap();
        println!(
            "{caller}: {} download(s), d1 {} = {file}'s bytes: {}",
            listed["downloads"].as_array().unwrap().len(),
            got["name"],
            bytes.as_deref() == Some(&fs::read(site.join(file)).unwrap()[..])
        );
        assert_eq!(listed["downloads"].as_array().unwrap().len(), 1);
        assert_eq!(got["name"], "statement.csv");
        assert_eq!(bytes.unwrap(), fs::read(site.join(file)).unwrap());
    }

    // A page that asks for a passkey as it loads, with no conditional
    // mediation: the browser's or the OS's own sheet.
    h.call(
        CALLER,
        "tab",
        &a,
        json!({"action": "new", "url": format!("{base}/passkey-prompt.html")}),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    h.call(CALLER, "tab", &a, json!({"action": "close"}))
        .await
        .unwrap();

    // Nothing so far brought the browser to the front: launch, a second
    // session's window, new tabs, downloads, a passkey prompt. (A page's
    // own popup or alert can: Chrome raises the window a page opens or
    // blocks, so this is checked first.)
    let seen_front = fronted.lock().unwrap().clone();
    println!("front apps seen: {seen_front:?}; browser {browser_a}");
    assert!(!seen_front.contains(&browser_a));

    // A popup belongs to the session whose page opened it.
    h.call(CALLER, "tab", &a, json!({"action": "switch", "tab": "t1"}))
        .await
        .unwrap();
    let page_a = h.call(CALLER, "observe", &a, json!({})).await.unwrap();
    let link = find(&page_a, "link", "Open next in a new tab");
    let clicked = h
        .call(CALLER, "do", &a, act(&format!("click {link}")))
        .await
        .unwrap();
    println!("popup in a: {}", clicked["trail"][0]["events"]);
    let tabs = |seen: &serde_json::Value| {
        seen["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tab| {
                tab["url"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_string()
            })
            .collect::<Vec<_>>()
    };
    let seen_a = h.call(CALLER, "observe", &a, json!({})).await.unwrap();
    let seen_b = h.call(other, "observe", &b, json!({})).await.unwrap();
    println!("tabs: a {:?}, b {:?}", tabs(&seen_a), tabs(&seen_b));
    assert_eq!(
        tabs(&seen_a),
        [
            "alert.html",
            "twin-download.html?file=report.csv",
            "next.html"
        ]
    );
    assert_eq!(seen_a["tabs"][2]["opener"], "t1");
    assert_eq!(
        tabs(&seen_b),
        ["files.html", "twin-download.html?file=invoice-2026-09.csv"]
    );

    // The plan went on in the popup; back to the first tab.
    assert_eq!(seen_a["tab"], clicked["trail"][0]["followed"]);
    h.call(CALLER, "tab", &a, json!({"action": "switch", "tab": "t1"}))
        .await
        .unwrap();

    // A dialog is its own session's: the other reads on and has none.
    let page_a = h.call(CALLER, "observe", &a, json!({})).await.unwrap();
    let shown = find(&page_a, "button", "Show alert");
    let clicked = h
        .call(CALLER, "do", &a, act(&format!("click {shown}")))
        .await
        .unwrap();
    println!("dialog in a: {}", clicked["trail"][0]["events"]);
    assert_eq!(clicked["trail"][0]["events"][0]["event"], "dialog");
    let seen = h.call(other, "observe", &b, json!({})).await.unwrap();
    assert_eq!(seen["title"], "latch twin downloads");
    let none = h
        .call(other, "dialog", &b, json!({"accept": true}))
        .await
        .unwrap_err();
    println!("dialog accept in b: {}", none.code);
    assert_eq!(none.code, "no_dialog");
    h.call(CALLER, "dialog", &a, json!({"accept": true}))
        .await
        .unwrap();

    // The id is the capability: another caller with the right id gets
    // not_owner for every command, and nothing reaches the session.
    let mut refused = Vec::new();
    for command in [
        "observe",
        "text",
        "screenshot",
        "tab",
        "dialog",
        "eval",
        "downloads",
        "download_get",
        "do",
        "find",
        "wait",
        "login",
        "close",
    ] {
        let failure = h.call(other, command, &a, json!({})).await.unwrap_err();
        refused.push((command, failure.exit, failure.code));
    }
    println!("b on a's id: {refused:?}");
    assert!(
        refused
            .iter()
            .all(|(_, exit, code)| *exit == crate::failure::Exit::Denied && code == "not_owner")
    );

    // The caller's profile runs one session at a time: another open by it
    // is refused, and starts no browser.
    // The device a site sees: Camoufox's comes from the profile's
    // fingerprint.
    let device = json!({"script":
        "[navigator.userAgent, navigator.hardwareConcurrency, screen.width, screen.height].join(' ')"});
    let device_a = h.call(CALLER, "eval", &a, device.clone()).await.unwrap();
    let second = h
        .call(
            CALLER,
            "open",
            named,
            json!({"url": format!("{base}/next.html")}),
        )
        .await
        .unwrap_err();
    println!(
        "a second open by the caller: {} {}",
        second.code, second.message
    );
    assert_eq!(second.code, "profile_in_use");
    assert!(second.message.contains("latch browser tab new URL"));
    let guessed = format!("s{}", "0".repeat(32));
    let hash_a = h.audits[0]["session"].as_str().unwrap().to_string();
    for (command, args) in [
        ("observe", json!({})),
        ("do", act("scroll down")),
        ("close", json!({})),
    ] {
        for id in [&guessed, &hash_a] {
            let failure = h.call(CALLER, command, id, args.clone()).await.unwrap_err();
            assert_eq!(failure.code, "no_such_session", "{command}");
        }
    }
    let listed = h.call(CALLER, "sessions", "", json!({})).await.unwrap();
    println!("sessions: {listed}");
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sessions"][0]["engine"], named);
    let text = listed.to_string();
    assert!(!text.contains(&a) && !text.contains(&b));
    let theirs = h.call(other, "sessions", "", json!({})).await.unwrap();
    assert_eq!(theirs["sessions"].as_array().unwrap().len(), 1);

    // Closing a session leaves its profile, and the others working.
    h.call(CALLER, "close", &a, json!({})).await.unwrap();
    h.browsers.settled().await;
    drop(entry_a);
    println!("a's profile after close: exists {}", profile_a.exists());
    assert!(profile_a.is_dir());
    let seen = h.call(other, "observe", &b, json!({})).await.unwrap();
    assert_eq!(seen["title"], "latch twin downloads");

    // The caller's next session runs on the same profile: a's cookie and
    // storage are there, on the same device, and none of a's tabs.
    let (c, _) = h
        .open(
            CALLER,
            engine,
            json!({"url": format!("{base}/next.html"), "task": "task-c"}),
        )
        .await;
    assert_ne!(a, c);
    let entry_c = h.browsers.session(&c, CALLER).await.unwrap();
    assert_eq!(entry_c.runtime.profile(), profile_a);
    let kept = h
        .call(
            CALLER,
            "eval",
            &c,
            json!({"script": "document.cookie + ' ' + localStorage.getItem('kept')"}),
        )
        .await
        .unwrap();
    let seen_c = h.call(CALLER, "observe", &c, json!({})).await.unwrap();
    let device_c = h.call(CALLER, "eval", &c, device.clone()).await.unwrap();
    println!(
        "the caller's next session: {kept}; tabs {:?}; device {device_a} then {device_c}",
        tabs(&seen_c)
    );
    assert!(kept["value"].as_str().unwrap().contains("signed_in=yes"));
    assert!(kept["value"].as_str().unwrap().ends_with(" yes"));
    assert_eq!(tabs(&seen_c), ["next.html"]);
    assert_eq!(device_a["value"], device_c["value"]);
    let cookie = h
        .call(other, "eval", &b, json!({"script": "document.cookie"}))
        .await
        .unwrap();
    assert!(!cookie["value"].as_str().unwrap().contains("signed_in"));
    drop(entry_c);
    h.call(CALLER, "close", &c, json!({})).await.unwrap();

    // An owner device ends any session by its hash, as the dashboard shows
    // it; an agent can't, and nobody closes another's session by its id.
    let hash_b = h.audits[1]["session"].as_str().unwrap().to_string();
    let device = host::Caller {
        key: "owner-device",
        device: true,
        gate: None,
    };
    let agent = h
        .call(CALLER, "close", &hash_b, json!({}))
        .await
        .unwrap_err();
    let (by_id, _) = run_as(&h.browsers, device, "close", &b, json!({})).await;
    println!(
        "close b: an agent by hash {}, the device by id {}",
        agent.code,
        by_id.as_ref().unwrap_err().code
    );
    assert_eq!(agent.code, "no_such_session");
    assert_eq!(by_id.unwrap_err().code, "not_owner");
    let (closed, record) = run_as(&h.browsers, device, "close", &hash_b, json!({})).await;
    println!(
        "the device by hash: {}; audit {record}",
        closed.as_ref().unwrap()
    );
    assert_eq!(closed.unwrap()["closed"], true);
    assert_eq!(record["session"], json!(hash_b));
    assert_eq!(record["by_owner_device"], true);
    let gone = h.call(other, "observe", &b, json!({})).await.unwrap_err();
    assert_eq!(gone.code, "no_such_session");
    h.browsers.settled().await;
    println!("runtime after the close: alive {}", entry_b.runtime.alive());
    assert!(!entry_b.runtime.alive());
    drop(entry_b);
    assert!(profile_b.is_dir());

    // A host that stops closes the sessions still open; their profiles
    // stay for the next host, which removes only an earlier latch's
    // folders.
    let (d, _) = h
        .open(CALLER, engine, json!({"url": format!("{base}/next.html")}))
        .await;
    let profile_d = h
        .browsers
        .session(&d, CALLER)
        .await
        .unwrap()
        .runtime
        .profile();
    assert_eq!(profile_d, profile_a);
    h.browsers.close_all().await;
    let retired = [
        state.join("browser/sessions/left-by-a-killed-host"),
        state.join("browser/profiles/default"),
    ];
    for folder in &retired {
        fs::create_dir_all(folder.join("data")).unwrap();
    }
    let mut next = Host::new(&state);
    println!(
        "after the host stopped: profile exists {}; an earlier latch's folders exist {:?}",
        profile_d.exists(),
        retired.iter().map(|f| f.exists()).collect::<Vec<_>>()
    );
    assert!(profile_d.is_dir() && profile_b.is_dir());
    assert!(retired.iter().all(|folder| !folder.exists()));
    let (e, _) = next
        .open(CALLER, engine, json!({"url": format!("{base}/next.html")}))
        .await;
    let kept = next
        .call(CALLER, "eval", &e, json!({"script": "document.cookie"}))
        .await
        .unwrap();
    println!("after a host restart: {kept}");
    assert!(kept["value"].as_str().unwrap().contains("signed_in=yes"));
    next.call(CALLER, "close", &e, json!({})).await.unwrap();
    next.browsers.settled().await;
}

async fn one_sessions_wait_does_not_hold_the_browser_for_another(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let frames = test_site();
    let base = frames.split("/frames.html").next().unwrap().to_string();
    let cross = frames.split("cross=").nth(1).unwrap();
    let mut h = Host::new(&state);
    let (a, _) = h
        .open(CALLER, engine, json!({"url": format!("{base}/next.html")}))
        .await;
    // Another caller's: one caller's profile runs one session at a time.
    let other = "another-caller";
    let (b, _) = h
        .open(
            other,
            engine,
            json!({"url": format!("http://localhost:{cross}/files.html")}),
        )
        .await;
    let started = std::time::Instant::now();
    let slow = async {
        let (result, _) = run_as(
            &h.browsers,
            CALLER.into(),
            "do",
            &a,
            act("scroll down -> text: never on this page"),
        )
        .await;
        (result, started.elapsed())
    };
    let quick = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut done = Vec::new();
        for line in ["scroll down", "scroll up", "scroll down"] {
            let (result, _) = run_as(&h.browsers, other.into(), "do", &b, act(line)).await;
            result.unwrap();
            done.push(started.elapsed());
        }
        done
    };
    let ((slow, slow_took), quick) = tokio::join!(slow, quick);
    println!(
        "a's step stopped {} after {slow_took:?}; b's three steps done at {quick:?}",
        slow.unwrap_err().code
    );
    // A's check waits out its 10 s; b's steps don't wait for it.
    assert!(slow_took >= Duration::from_secs(9));
    assert!(*quick.last().unwrap() < slow_took / 2, "{quick:?}");
    for (caller, id) in [(CALLER, &a), (other, &b)] {
        h.call(caller, "close", id, json!({})).await.unwrap();
    }
}

/// An answer shows the elements on screen and the frames they are in;
/// `observe --all` lists the rest, whose refs work, and a scroll brings
/// them into the bounded view.
async fn an_answer_shows_the_screen_and_observe_all_every_element(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let page = br#"<!doctype html><title>long page</title>
        <button>Top</button>
        <iframe src="/frame.html" style="height:80px"></iframe>
        <div style="height:4000px"></div>
        <button onclick="this.after('Bottom pressed')">Bottom</button>"#;
    let frame = b"<!doctype html><button>In frame</button>";
    let port = serve(vec![
        ("/".into(), page.to_vec()),
        ("/frame.html".into(), frame.to_vec()),
    ]);
    let mut h = Host::new(&state);
    let (id, opened) = h
        .open(
            CALLER,
            engine,
            json!({"url": format!("http://127.0.0.1:{port}/")}),
        )
        .await;
    let names = |page: &serde_json::Value| -> Vec<String> {
        page["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect()
    };
    println!("open: {:?}; omitted: {}", names(&opened), opened["omitted"]);
    assert_eq!(names(&opened), ["Top", "In frame"]);
    assert_eq!(opened["frames"][1]["frame"], "f1");
    assert!(
        opened["omitted"]
            .as_str()
            .unwrap()
            .starts_with("1 element (off screen")
    );

    let all = h
        .call(CALLER, "observe", &id, json!({"all": true}))
        .await
        .unwrap();
    assert_eq!(names(&all), ["Top", "Bottom", "In frame"]);
    assert!(all.get("omitted").is_none());
    let bottom = find(&all, "button", "Bottom");
    let clicked = h
        .call(
            CALLER,
            "do",
            &id,
            act(&format!("click {bottom} -> text: Bottom pressed")),
        )
        .await
        .unwrap();
    assert_eq!(clicked["status"], "reached");
    // Scrolled to it by the click, it is on screen now.
    let now = h.call(CALLER, "observe", &id, json!({})).await.unwrap();
    println!("after the click: {:?}", names(&now));
    assert!(names(&now).contains(&"Bottom".to_string()));
    assert!(!names(&now).contains(&"Top".to_string()));

    // A page's own value, however it looks, is not latch's page.
    let mine = json!({"snapshot": "o9", "elements": [{"ref": "e1", "offscreen": true}]});
    let evaluated = h
        .call(CALLER, "eval", &id, json!({"script": format!("({mine})")}))
        .await
        .unwrap();
    assert_eq!(evaluated["value"], mine);
    h.call(CALLER, "close", &id, json!({})).await.unwrap();
}

/// Tagged `mac`: what macOS can answer differently from Linux (see
/// `conformance!`).
mod mac {
    use super::*;

    #[tokio::test]
    async fn chrome_can_hand_off_with_an_alert_open() {
        chrome_handoff_with_alert("front").await;
    }

    #[tokio::test]
    async fn chrome_can_take_back_a_page_with_an_alert_open() {
        chrome_handoff_with_alert("forget").await;
    }

    async fn chrome_handoff_with_alert(op: &str) {
        let (_dir, state, _area) = test_state("cft");
        let mut session =
            Session::start_with(&latch(), &state, "cft", Duration::from_secs(120), HEADLESS)
                .await
                .unwrap();
        let url = test_site().replace("frames.html", "alert.html");
        let page = session
            .call(json!({"op": "open", "url": url}))
            .await
            .unwrap()
            .result;
        if op == "forget" {
            session.call(json!({"op": "front"})).await.unwrap();
        }
        let target = find(&page, "button", "Show alert");
        let alerted = session
            .call(json!({"op": "act", "action": "click", "target": target}))
            .await
            .unwrap();
        assert_eq!(alerted.result["blocked_by_dialog"], true);
        tokio::time::timeout(Duration::from_secs(5), session.call(json!({"op": op})))
            .await
            .expect("handoff waited on the alert")
            .unwrap();
        session
            .call(json!({"op": "dialog", "accept": true}))
            .await
            .unwrap();
        session.call(json!({"op": "observe"})).await.unwrap();
        session.close().await.unwrap();
    }

    /// A browser that does not close in time is stopped, every process of
    /// its engine with it (Camoufox's helper and browser lead groups of
    /// their own), before its profile is free for the next session: never
    /// two browsers on one profile. (On Linux the worker's bubblewrap
    /// takes them with it.)
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_browser_that_will_not_close_is_gone_before_its_profile_is_free() {
        let (dir, state, _area) = test_state("camoufox");
        // A worker whose engine is a process group of its own that answers
        // the open and never the close.
        let worker = dir.path().join("stuck-worker");
        fs::write(
            &worker,
            r#"#!/bin/sh
set -m
sleep 600 </dev/null >/dev/null 2>&1 &
engine=$!
echo "{\"ok\": {\"engine\": \"camoufox\", \"pid\": $engine, \"groups\": [$engine]}}"
read -r open
echo '{"ok": {"result": {}, "audit": {}}}'
while read -r ignored; do :; done
"#,
        )
        .unwrap();
        fs::set_permissions(&worker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut h = Host::new(&state);
        h.browsers.test = Some((worker, Vec::new()));
        let (id, _) = h.open(CALLER, "camoufox", json!({})).await;
        let entry = h.browsers.session_for_test(&id).await;
        let engine = entry.runtime.ready["pid"].as_i64().unwrap() as libc::pid_t;
        drop(entry);
        // Not `h.call`, which waits for a closed browser to be gone.
        h.browsers.close(&id, CALLER).await.unwrap();
        let refused = h
            .call(CALLER, "open", "camoufox", json!({}))
            .await
            .unwrap_err();
        assert_eq!(refused.code, "profile_in_use", "not free while it closes");
        h.browsers.settled().await;
        // SAFETY: signal 0 only asks whether the group has a process left.
        let left = unsafe { libc::killpg(engine, 0) } == 0;
        println!("after the close timed out: the engine's group is left: {left}");
        assert!(!left);
        let (again, _) = h.open(CALLER, "camoufox", json!({})).await;
        h.call(CALLER, "close", &again, json!({})).await.unwrap();
        h.browsers.settled().await;
    }

    /// Camoufox runs with the prefs that open every window a page opens
    /// (`window.open`, with features or without, or a `target=_blank` link) as a
    /// tab that loads in the background; Firefox keeps the ones that differ from
    /// its defaults in the profile's `prefs.js` as it quits. Whether a window
    /// then stays behind the owner's needs a screen to tell: Playwright keeps
    /// every page active, and Camoufox reports a made-up screen. It never
    /// loads the OS's client certificates (the owner's keychain).
    #[tokio::test]
    async fn camoufox_runs_with_page_windows_as_background_tabs() {
        let (_dir, state, _area) = test_state("camoufox");
        let session = Session::start_with(
            &latch(),
            &state,
            "camoufox",
            Duration::from_secs(120),
            HEADLESS,
        )
        .await
        .unwrap();
        // Read once the browser has quit, before its runtime (and the
        // profile) is gone.
        let (runtime, profile) = (session.runtime.clone(), session.profile());
        session.close().await.unwrap();
        let prefs = fs::read_to_string(profile.join("data/prefs.js")).unwrap();
        drop(runtime);
        if HEADLESS && cfg!(target_os = "macos") {
            assert!(
                prefs.contains(r#"user_pref("widget.macos.allow-native-select", false);"#),
                "headless Firefox must disable native macOS select menus"
            );
        }
        // On macOS, where Firefox loads the OS's client certificates (the
        // owner's keychain) by default, turning that off shows in `prefs.js`.
        if cfg!(target_os = "macos") {
            assert!(
                prefs.contains(r#"user_pref("security.osclientcerts.autoload", false);"#),
                "Camoufox must not load the keychain's client certificates"
            );
        }
        for pref in [
            r#"user_pref("browser.link.open_newwindow.restriction", 0);"#,
            r#"user_pref("browser.tabs.loadDivertedInBackground", true);"#,
        ] {
            assert!(prefs.contains(pref), "{pref} is not in force");
        }
    }

    /// A tab its popup hid keeps the browser's own priority: macOS's
    /// background band (Chrome's process priority policy puts a hidden
    /// tab's renderer there) starves it on a busy machine, and the session
    /// still acts in that tab.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn cft_keeps_a_tab_its_popup_hid_at_the_browsers_priority() {
        let (_dir, state, _area) = test_state("cft");
        let base = test_site()
            .split("/frames.html")
            .next()
            .unwrap()
            .to_string();
        let mut h = Host::new(&state);
        let (id, page) = h
            .open(CALLER, "cft", json!({"url": format!("{base}/alert.html")}))
            .await;
        let link = find(&page, "link", "Open next in a new tab");
        h.call(CALLER, "do", &id, act(&format!("click {link}")))
            .await
            .unwrap();
        h.call(CALLER, "tab", &id, json!({"action": "switch", "tab": "t1"}))
            .await
            .unwrap();
        let shown = h
            .call(
                CALLER,
                "eval",
                &id,
                json!({"script": "document.visibilityState"}),
            )
            .await
            .unwrap();
        assert_eq!(shown["value"], "hidden");
        tokio::time::sleep(Duration::from_secs(2)).await;

        let entry = h.browsers.session(&id, CALLER).await.unwrap();
        let browser = entry.runtime.ready["pid"].as_u64().unwrap().to_string();
        let out = Command::new("/bin/ps")
            .args(["-Aww", "-o", "pid=,pgid=,pri=,args="])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&out.stdout);
        let rows: Vec<Vec<&str>> = listed
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .filter(|fields| fields.len() > 3 && fields[1] == browser)
            .collect();
        let priority = |fields: &Vec<&str>| fields[2].parse::<u32>().unwrap();
        let own = rows
            .iter()
            .find(|fields| fields[0] == browser)
            .map(priority);
        let renderers: Vec<(&str, u32)> = rows
            .iter()
            .filter(|fields| fields.contains(&"--type=renderer"))
            .map(|fields| (fields[0], priority(fields)))
            .collect();
        println!("browser priority {own:?}; renderers (pid, priority): {renderers:?}");
        assert!(!renderers.is_empty());
        assert!(
            renderers.iter().all(|(_, pri)| Some(*pri) == own),
            "{renderers:?}"
        );
        drop(entry);
        h.call(CALLER, "close", &id, json!({})).await.unwrap();
    }
}

fn safari_worker(dir: &Path) -> PathBuf {
    // Simulate the selected engine and a shop that checks both login fields.
    let worker = dir.join("safari-worker");
    fs::write(
        &worker,
        r#"#!/usr/bin/env python3
import json, sys
from pathlib import Path
worker, engine = sys.argv[0], sys.argv[sys.argv.index("--engine") + 1]
def reply(**data):
    print(json.dumps(data), flush=True)
with open(worker+".starts","a") as log: print(engine,file=log)
if engine=="safari" and Path(worker+".locked").exists():
    reply(error=dict(exit=1,code="screen_locked",message="locked",details={}))
    sys.exit()
reply(ok=dict(engine=engine,pid=None,groups=[]))
origin = "https://shop.example"
values, text = {}, "Sign in"
for line in sys.stdin:
    call = json.loads(line)
    op = call["op"]
    if op in ("open", "tab"):
        with open(worker+".calls","a") as log: print(engine,call.get("url"),file=log)
        if engine == "safari": origin = call.get("url") or "about:blank"
    if op == "act" and call["action"] == "click":
        origin = {"e1":"https://shop.example/cart","e2":"https://pay.example/checkout","e3":"https://start.example/cart","e4":"https://start.example/slow"}[call["target"]]
    if op == "glance" and origin == "https://start.example/slow":
        text = "timeout"
    if op == "page" and text == "timeout":
        reply(error=dict(exit=1,code="engine_error",message="page timeout",details={}))
        continue
    if op == "glance" and origin == "https://start.example/cart":
        origin = "https://pay.example/checkout"
    if op in ("wait", "view") or origin == "https://shop.example/redirect":
        origin, text = "https://bank.example/account", "Account balance"
    result = dict(url=origin,text=text)
    if op == "wait": result = dict(met=call["condition"]["text"] == text)
    if op == "prepare_fill":
        def box(label,ref):
            return dict(origin=origin,ref=ref,kind="text",tag="input",type="password" if label=="password" else "email")
        result = dict(top_origin=origin,fields=[dict(field=k,boxes=[box(k,r)]) for k,[r] in call["fields"]])
    if op == "set_value":
        values[call["target"]] = call["value"]
        result = dict(held=True)
    if op == "fill_submit" and values == {"e1":"morgan@example.com","e2":"made-up-pass-9d27"}:
        text = "Morgan order 58391"
    if op == "fill_cleanup": result = dict(clean=True)
    reply(ok=dict(result=result,audit={}))
    if op == "close": break
"#,
    )
    .unwrap();
    fs::set_permissions(&worker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    worker
}
