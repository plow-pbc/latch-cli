//! `plow setup`'s Plow sign-in. latch holds the owner's login, never plow:
//! setup asks latch whether it has one and, when it has none, drives
//! latch's sign-in by text (`latch login --events`), showing the person the
//! code to text, where to and a QR code that opens Messages with it.

use std::io::{BufRead, BufReader, IsTerminal};
use std::path::Path;
use std::process::Stdio;

use serde_json::Value;

use crate::failure::{FAILED, Failure};

/// Signs this machine's latch in to Plow as the owner, unless it already
/// is: the machine's name in the owner's account. Known limit: a saved
/// login Plow has since revoked still counts, until a request with it fails.
pub fn sign_in(latch: &Path) -> Result<String, Failure> {
    if let Some(name) = owner(latch)? {
        signed_in(&name);
        return Ok(name);
    }
    // The code to text is shown only to a person at a terminal, never to
    // a file or a pipe that could keep it.
    if !std::io::stderr().is_terminal() {
        let message = "signing in to Plow by text needs a terminal".to_string();
        return Err(Failure::new(FAILED, message).next("plow setup"));
    }
    by_text(latch)
}

/// latch's sign-in by text: the machine's name once the owner has texted
/// the code.
fn by_text(latch: &Path) -> Result<String, Failure> {
    let mut login = crate::background::for_owner(latch)
        .args(["login", "--events"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // Its failure is an `error` event too.
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| cannot_run(latch, &e))?;
    let events = BufReader::new(login.stdout.take().expect("stdout is piped"));
    let (mut ended, mut waiting) = (Value::Null, None);
    for line in events.lines().map_while(Result::ok) {
        let event: Value = serde_json::from_str(&line).unwrap_or_default();
        match event["type"].as_str() {
            Some("code") => {
                show(&event);
                waiting = Some(crate::progress::Spinner::start("Waiting for your text…"));
            }
            Some("verified" | "expired" | "error") => ended = event,
            _ => {}
        }
    }
    let _ = login.wait();
    drop(waiting);
    if ended["type"] != "verified" {
        // latch's own way out (another name, say) where it gives one.
        let error = &ended["error"];
        let why = error["message"]
            .as_str()
            .unwrap_or("the sign-in by text did not finish");
        let next = error["next"].as_str().unwrap_or("plow setup");
        return Err(Failure::new(FAILED, format!("Plow sign-in failed: {why}")).next(next));
    }
    let peer = &ended["peer"];
    let name = peer["name"].as_str().filter(|_| peer["kind"] == "device");
    let name = name.ok_or_else(|| {
        let message = "latch signed in, but not with your own Plow login".to_string();
        Failure::new(FAILED, message).next("latch status --local")
    })?;
    signed_in(name);
    Ok(name.to_string())
}

/// Said with setup's other steps, on stdout: stderr is for its error.
fn signed_in(name: &str) {
    crate::progress::done(&format!("Signed in to Plow as {name}"));
}

/// The machine's name, when `latch status --local` says latch holds the
/// owner's login (Plow calls it a device's).
fn owner(latch: &Path) -> Result<Option<String>, Failure> {
    let out = crate::background::for_owner(latch)
        .args(["status", "--local"])
        .output()
        .map_err(|e| cannot_run(latch, &e))?;
    let status: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if !out.status.success() || status.is_null() {
        let why = String::from_utf8_lossy(&out.stderr);
        let message = format!("`latch status --local` failed: {}", why.trim());
        return Err(Failure::new(FAILED, message));
    }
    let name = status["this_machine"]["name"].as_str().unwrap_or_default();
    Ok((status["login"]["kind"] == "device").then(|| name.to_string()))
}

/// What to text and where: a QR code for a phone's camera, a link for
/// Messages on this Mac, and the code and number written out.
fn show(event: &Value) {
    let field = |key: &str| event[key].as_str().unwrap_or_default();
    let (code, to) = (field("code"), field("send_to_display"));
    eprintln!("  Sign in by texting from your phone. Scan this, or\n  text {code} to {to}.\n");
    let qr = qrcode::QrCode::new(field("smsto")).expect("a short text fits in a QR code");
    let drawn = qr.render::<qrcode::render::unicode::Dense1x2>().build();
    for line in drawn.lines() {
        eprintln!("    \x1b[30;107m{line}\x1b[0m");
    }
    let link = field("sms_link");
    eprintln!("\n  Open in Messages: \x1b]8;;{link}\x1b\\{link}\x1b]8;;\x1b\\\n");
}

fn cannot_run(latch: &Path, e: &std::io::Error) -> Failure {
    Failure::new(FAILED, format!("Can't run {}: {e}", latch.display()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::*;

    /// A stand-in latch that logs each command line. It is signed in once
    /// its folder holds `owner`; its `login --events` prints `events`.
    fn fake_latch(dir: &Path, events: &str) -> PathBuf {
        let path = dir.join("latch");
        let d = dir.display();
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{d}/calls'\ncase \"$*\" in\n\
             'status --local') if [ -e '{d}/owner' ]; then \
             echo '{{\"login\":{{\"kind\":\"device\"}},\"this_machine\":{{\"name\":\"mac\"}}}}'; \
             else echo '{{\"login\":null,\"this_machine\":{{\"name\":null}}}}'; fi;;\n\
             'login --events') {events};;\nesac\n"
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    const CODE: &str = r#"echo '{"type":"code","code":"123456","send_to":"+15550100000","send_to_display":"+1 555-010-0000","smsto":"SMSTO:+15550100000:123456","sms_link":"sms:+15550100000?&body=123456"}'; echo '{"type":"waiting"}'"#;

    fn calls(dir: &Path) -> String {
        fs::read_to_string(dir.join("calls")).unwrap()
    }

    #[test]
    fn a_signed_in_owner_is_reused_without_a_code() {
        let dir = tempfile::tempdir().unwrap();
        let latch = fake_latch(dir.path(), "exit 9");
        fs::write(dir.path().join("owner"), "").unwrap();
        assert_eq!(sign_in(&latch).unwrap(), "mac");
        assert_eq!(calls(dir.path()), "status --local\n");
    }

    #[test]
    fn signing_in_by_text_ends_with_the_owner_signed_in() {
        let dir = tempfile::tempdir().unwrap();
        let verified = r#"echo '{"type":"verified","peer":{"name":"mac","kind":"device"}}'"#;
        let latch = fake_latch(dir.path(), &format!("{CODE}; {verified}"));
        assert_eq!(by_text(&latch).unwrap(), "mac");
        assert_eq!(calls(dir.path()), "login --events\n");
    }

    /// nextest gives a test a pipe for stderr, which must never get a code.
    #[test]
    fn with_no_terminal_no_sign_in_by_text_starts() {
        assert!(!std::io::stderr().is_terminal(), "run it as nextest does");
        let dir = tempfile::tempdir().unwrap();
        let failure = sign_in(&fake_latch(dir.path(), CODE)).unwrap_err();
        assert!(failure.message.contains("needs a terminal"));
        assert_eq!(calls(dir.path()), "status --local\n");
    }

    /// An agent's credential in the environment logs latch in as that
    /// agent, with no code.
    #[test]
    fn a_code_never_texted_or_a_login_not_the_owners_fails() {
        let expired = format!("{CODE}; echo '{{\"type\":\"expired\"}}'; exit 1");
        let agent = r#"echo '{"type":"verified","peer":{"name":"robin","kind":"agent"}}'"#;
        for (events, expected) in [
            (expired.as_str(), "did not finish"),
            (agent, "not with your own"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let failure = by_text(&fake_latch(dir.path(), events)).unwrap_err();
            assert!(failure.message.contains(expected), "{}", failure.message);
        }
    }
}
