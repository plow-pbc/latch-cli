//! Setup's agent step: the person picks a free number and names their agent,
//! the number's persona name offered, since texts from it show that name;
//! latch creates it with their owner login (plow never holds that login), the
//! agent's line greets them, and its credential lands in
//! `ROOT/<slug>/.plow/agent.env`. Safe to rerun: an unfinished create is
//! replayed with its key, and an agent's credential is never overwritten. A
//! latch stopped mid-create leaves its temporary file, which the person moves
//! aside before the replay.

use std::fs;
use std::io::{BufRead, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::failure::{FAILED, Failure, NEEDS_SETUP, code::outcome_unknown as OUTCOME_UNKNOWN};

/// An agent with its folder ready.
#[derive(Debug)]
pub struct Agent {
    pub folder: PathBuf,
    pub name: String,
    pub number: String,
}

/// A create sent but not known to have finished, kept until the credential
/// is saved: Plow answers its key again with the same agent and no second
/// greeting.
#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    line: String,
    name: String,
}

/// A free number, and its persona's name, which texts from it show; none
/// for an unnamed line.
#[derive(Clone, Debug)]
struct Line {
    uid: String,
    number: String,
    persona: Option<String>,
}

/// What `make` calls before anything texts the person.
pub type Ready<'a> = dyn FnMut(&Agent, bool, &mut dyn BufRead) -> Result<(), Failure> + 'a;

/// Asks for a free number, then a name, and has `latch` create the agent in
/// a folder under `root`, talking to the person over `input` and `out`.
/// With no number free, only the name is asked: an agent already in its
/// folder needs none.
/// `ready` has the agent, whether it is new, and the input: after each
/// number the person picks and before latch makes the agent with it, so
/// nothing texts them until it returns; otherwise before the agent is
/// returned.
pub fn make(
    latch: &Path,
    root: &Path,
    input: &mut impl BufRead,
    out: &mut impl Write,
    ready: &mut Ready,
) -> Result<Agent, Failure> {
    let free = free_lines(latch)?;
    let mut first = match free.is_empty() {
        true => None,
        false => Some(pick(&free, input, out)?),
    };
    let persona = first.as_ref().and_then(|line| line.persona.clone());
    let offered = persona.unwrap_or_else(|| "Agent".into());
    let (name, folder) = loop {
        let name = ask(input, out, &format!("  Name your agent [{offered}]: "))?;
        let name = if name.is_empty() {
            offered.clone()
        } else {
            name
        };
        let folder = root.join(slug(&name));
        if folder == root {
            writeln!(out, "A name needs a letter or a digit.").ok();
        } else if !folder.exists() {
            break (name, folder);
        } else {
            let question = format!("  {} already exists. Use it? [Y/n] ", folder.display());
            if !ask(input, out, &question)?.to_lowercase().starts_with('n') {
                break (name, folder);
            }
        }
    };
    let home = folder.join(".plow");
    let env = home.join("agent.env");
    let pending_file = home.join("setup.json");
    fs::create_dir_all(&home).map_err(|err| failed(&home, err))?;
    // One setup per folder at a time, so none replaces another's pending
    // create; held until this one returns.
    let lock_file = home.join("setup.lock");
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_file)
        .map_err(|err| failed(&lock_file, err))?;
    if lock.try_lock().is_err() {
        let message = format!(
            "another plow setup is using {}; let it finish",
            folder.display()
        );
        return Err(fail(message));
    }
    if env.exists() {
        // A create that finished as an earlier setup stopped.
        if pending_file.exists() {
            finish_create(&folder, &env)?;
        }
        let agent = existing(latch, folder, &env)?;
        ready(&agent, false, input)?;
        return Ok(agent);
    }
    loop {
        let saved = pending(&folder);
        let resumed = saved.is_some();
        let pending = match saved {
            Some(pending) => pending,
            None => {
                let line = match first.take() {
                    Some(line) => line,
                    None => choose_line(latch, input, out)?,
                };
                if let Some(persona) = line.persona.as_ref().filter(|p| **p != name) {
                    let number = &line.number;
                    writeln!(out, "  Texts from {number} will show the name {persona}.").ok();
                }
                let picked = Agent {
                    folder: folder.clone(),
                    name: name.clone(),
                    number: line.number,
                };
                ready(&picked, true, input)?;
                let key = format!("{:032x}", rand::random::<u128>());
                Pending {
                    key,
                    line: line.uid,
                    name: name.clone(),
                }
            }
        };
        if !resumed {
            let json = serde_json::to_vec(&pending).expect("serializes");
            crate::replace_file(&pending_file, &json).map_err(|err| failed(&pending_file, err))?;
        }
        // On disk before Plow is asked, a resumed run's too: the key is how a
        // lost create is found again, even after a power loss.
        fs::File::open(&pending_file)
            .and_then(|file| file.sync_all())
            .map_err(|err| failed(&pending_file, err))?;
        crate::sync_dirs(&home).map_err(|err| failed(&home, err))?;
        let greeting = format!(
            "Hey! I'm {}, your new agent. You can text me here anytime.",
            pending.name
        );
        let setting_up = format!("Setting up {}…", pending.name);
        // `--name=`, so a name starting with `-` is still the name.
        let made = crate::progress::spin(&setting_up, || {
            latch_json(
                latch,
                &[
                    "agents",
                    "new",
                    "--own",
                    "--credential-file",
                    env.to_str().expect("a UTF-8 home"),
                    &format!("--name={}", pending.name),
                    "--line",
                    &pending.line,
                    "--greeting",
                    &greeting,
                    "--idempotency-key",
                    &pending.key,
                ],
            )
        });
        let failure = match made {
            Ok(made) => {
                finish_create(&folder, &env)?;
                let agent = Agent {
                    folder,
                    name: text(&made, "/agent/name"),
                    number: text(&made, "/agent/line/number"),
                };
                let (name, number) = (&agent.name, &agent.number);
                crate::progress::done(&format!("{name} is {number}"));
                match made["greeting"].as_str() {
                    Some("sent") => crate::progress::done(&format!("{name} texted you")),
                    Some("failed") => crate::progress::warn(&format!("{name}'s hello didn't send")),
                    _ => crate::progress::warn(&format!(
                        "Couldn't confirm that {name}'s hello was sent"
                    )),
                }
                // A create an earlier setup chose, made now: the handoff is
                // the one for an agent already set up.
                if resumed {
                    ready(&agent, false, input)?;
                }
                return Ok(agent);
            }
            Err(failure) => failure,
        };
        // Refusals before anything was made drop the pending create; any
        // other failure keeps it, so the next run sends it again.
        match latch_code(&failure) {
            // A saved create whose line has left the list may still have
            // made the agent, so its key stays for the person to check.
            "no_such_line" if resumed => {
                let check = format!("{} agents", crate::setup::quoted(latch));
                let message = format!(
                    "The number an earlier setup of {} chose is gone, and that setup may have made your agent {}. Look for it with {check}; if it isn't there, delete {} and run plow setup again",
                    folder.display(),
                    pending.name,
                    pending_file.display()
                );
                return Err(Failure::new(OUTCOME_UNKNOWN, message).next(&check));
            }
            "line_taken" | "line_restricted" | "no_such_line" => {
                let _ = fs::remove_file(&pending_file);
                writeln!(out, "That number can't take your agent now; pick another.").ok();
            }
            "no_text_handle" => {
                let _ = fs::remove_file(&pending_file);
                let message = "Your Plow account has no phone number or Apple ID for your agent to text. Add one in Plow, then run plow setup again.";
                return Err(Failure::new(NEEDS_SETUP, message.into()));
            }
            "bad_name" => {
                let _ = fs::remove_file(&pending_file);
                return Err(failure);
            }
            "outcome_unknown" => {
                let message = "Plow may have made your agent, but its answer was lost: run plow setup again with the same name within 24 hours";
                return Err(Failure::new(OUTCOME_UNKNOWN, message.into()).next("plow setup"));
            }
            // With no agent.env there, what latch found is its own temporary
            // file, left by a latch stopped mid-create.
            "credential_file_exists" if fs::symlink_metadata(&env).is_err() => {
                let message = format!(
                    "An earlier setup of {} was interrupted. Once no plow setup and no `latch agents new` for it is running, move aside {} and run plow setup again with the same name, within 24 hours of that setup",
                    folder.display(),
                    home.join(".agent.env.latch-new").display()
                );
                return Err(Failure::new(NEEDS_SETUP, message));
            }
            _ => return Err(failure),
        }
    }
}

/// The agent `env` keeps the credential of, by the uid latch notes in it.
fn uid(env: &Path) -> Result<String, Failure> {
    let file = fs::read_to_string(env).map_err(|err| failed(env, err))?;
    let uid = file
        .lines()
        .find_map(|line| line.strip_prefix("# plow-agent-uid: "));
    let uid = uid.ok_or_else(|| fail(format!("{} names no agent", env.display())))?;
    Ok(uid.trim().to_string())
}

/// Ends the create pending in `folder`, whose credential latch saved: the
/// new agent's first session there will deliver what was said to it since
/// it was made (its record kept under the key kitchen's sous will use: the
/// folder's real path, the base of the credential in its `.plow`). The
/// credential's entry and that record are on disk before the pending
/// create, the key that recovers them, goes.
fn finish_create(folder: &Path, env: &Path) -> Result<(), Failure> {
    let home = folder.join(".plow");
    let at_home = |name: &str| (name == "PLOW_HOME").then(|| home.display().to_string());
    let base = crate::auth::resolve(&crate::auth::Sources::from_vars(at_home))?.api_base;
    let real = folder.canonicalize().map_err(|err| failed(folder, err))?;
    crate::claude::seed(&home, &real, &base, &uid(env)?)?;
    let _ = fs::remove_file(home.join("setup.json"));
    Ok(())
}

/// The folder's agent, already made: shown by latch from the uid its file
/// keeps.
fn existing(latch: &Path, folder: PathBuf, env: &Path) -> Result<Agent, Failure> {
    let shown = latch_json(latch, &["agents", "show", &uid(env)?])?;
    Ok(Agent {
        folder,
        name: text(&shown, "/agent/name"),
        number: text(&shown, "/agent/line/number"),
    })
}

/// The lines free for a new agent, as latch lists them.
fn free_lines(latch: &Path) -> Result<Vec<Line>, Failure> {
    let listed = latch_json(latch, &["agents", "lines"])?;
    let lines = listed["lines"].as_array().into_iter().flatten();
    let free = lines.filter(|line| line["available"] == true);
    let free = free.map(|line| Line {
        uid: text(line, "/uid"),
        number: text(line, "/number"),
        persona: line["name"].as_str().map(String::from),
    });
    Ok(free.collect())
}

/// The line the person takes of the free ones, which must be some.
fn choose_line(
    latch: &Path,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<Line, Failure> {
    let free = free_lines(latch)?;
    if free.is_empty() {
        return Err(fail(
            "Plow has no free number for an agent right now; try again later",
        ));
    }
    pick(&free, input, out)
}

/// Lists `free`, each number with its persona's name, with one picked at
/// random, so not everyone lands on the first, and returns the line the
/// person takes.
fn pick(free: &[Line], input: &mut impl BufRead, out: &mut impl Write) -> Result<Line, Failure> {
    let picked = rand::random_range(0..free.len());
    writeln!(out, "  Pick your agent's number:").ok();
    for (i, line) in free.iter().enumerate() {
        let mark = if i == picked { '*' } else { ' ' };
        let persona = line.persona.as_deref().unwrap_or_default();
        let shown = format!("{}  {persona}", line.number);
        writeln!(out, "  {mark} {}) {}", i + 1, shown.trim_end()).ok();
    }
    loop {
        let answer = ask(input, out, &format!("  Enter option [{}]: ", picked + 1))?;
        let chosen = match answer.as_str() {
            "" => Some(picked),
            number => number.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
        };
        if let Some(line) = chosen.and_then(|i| free.get(i)) {
            return Ok(line.clone());
        }
    }
}

/// The name in lowercase, with a `-` for each run of anything but letters
/// and digits: a folder name on any filesystem.
fn slug(name: &str) -> String {
    let lowered = name.to_lowercase();
    let words = lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    words.collect::<Vec<_>>().join("-")
}

fn pending(folder: &Path) -> Option<Pending> {
    serde_json::from_slice(&fs::read(folder.join(".plow/setup.json")).ok()?).ok()
}

/// One line of the person's answer, trimmed; their input ending stops setup.
pub(crate) fn ask(
    input: &mut (impl BufRead + ?Sized),
    out: &mut impl Write,
    question: &str,
) -> Result<String, Failure> {
    write!(out, "{question}").and_then(|()| out.flush()).ok();
    let mut answer = String::new();
    match input.read_line(&mut answer) {
        Ok(read) if read > 0 => Ok(answer.trim().to_string()),
        _ => Err(fail("setup needs answers on its input")),
    }
}

/// Runs latch and reads its JSON answer, or its error line as a failure
/// with latch's code in `latch_code`.
fn latch_json(latch: &Path, args: &[&str]) -> Result<Value, Failure> {
    let output = crate::background::for_owner(latch)
        .args(args)
        .output()
        .map_err(|err| failed(latch, err))?;
    if output.status.success() {
        return serde_json::from_slice(&output.stdout)
            .map_err(|_| fail("latch's answer was not JSON"));
    }
    let said: Value = serde_json::from_slice(&output.stderr).unwrap_or_default();
    let message = said["error"]["message"].as_str().unwrap_or("latch failed");
    let failure = fail(message).detail("latch_code", said["error"]["code"].clone());
    Err(match said["error"]["next"].as_str() {
        Some(next) => failure.next(next),
        None => failure,
    })
}

fn latch_code(failure: &Failure) -> &str {
    failure
        .details
        .get("latch_code")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .into()
}

fn fail(message: impl Into<String>) -> Failure {
    Failure::new(FAILED, message.into())
}

fn failed(path: &Path, err: std::io::Error) -> Failure {
    fail(format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in latch with three lines, the middle one held and the last
    /// one unnamed; with a `full` file in its folder, all held. `agents new`
    /// writes the credential file as latch does, unless a `fail` file in its
    /// folder holds an error code and exit status to answer with once.
    fn fake_latch(dir: &Path) -> PathBuf {
        let path = dir.join("latch");
        let d = dir.display();
        let script = format!(
            r#"#!/bin/sh
echo "$*" >> '{d}/calls'
case "$1 $2" in
"agents lines") [ -e '{d}/full' ] && free=false || free=true
  echo '{{"lines": [{{"uid": "ln_1", "number": "+15550000001", "name": "Cypress", "available": '$free'}},
  {{"uid": "ln_2", "number": "+15550000002", "name": "Elm", "available": false}},
  {{"uid": "ln_3", "number": "+15550000003", "name": null, "available": '$free'}}]}}';;
"agents show") echo '{{"agent": {{"name": "Robin", "line": {{"number": "+15550000003"}}}}}}';;
"agents new")
  if [ -e '{d}/fail' ]; then
    read -r code status < '{d}/fail'
    rm '{d}/fail'
    printf '{{"error": {{"code": "%s"}}}}' "$code" >&2
    exit "$status"
  fi
  while [ "$1" != --credential-file ]; do shift; done
  printf 'PLOW_AGENT_TOKEN=secret\n# plow-agent-uid: u1\n' > "$2"
  echo '{{"agent": {{"name": "Made", "line": {{"number": "+15550000003"}}}}, "greeting": "sent"}}';;
esac
"#
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn run(dir: &Path, answers: &str) -> (Result<Agent, Failure>, String) {
        let mut out = Vec::new();
        let made = make(
            &fake_latch(dir),
            &dir.join("agents"),
            &mut answers.as_bytes(),
            &mut out,
            &mut |_, _, _| Ok(()),
        );
        (made, String::from_utf8(out).unwrap())
    }

    /// The `agents new` command lines latch was given.
    fn creates(dir: &Path) -> Vec<String> {
        let calls = fs::read_to_string(dir.join("calls")).unwrap_or_default();
        calls
            .lines()
            .filter(|c| c.starts_with("agents new"))
            .map(String::from)
            .collect()
    }

    fn key(create: &str) -> &str {
        create.split("--idempotency-key ").nth(1).unwrap()
    }

    #[test]
    fn only_free_numbers_are_offered_one_picked_at_random_and_the_agent_greets() {
        let dir = tempfile::tempdir().unwrap();
        let (made, said) = run(dir.path(), "\nRobin Hood\n");
        let made = made.unwrap();
        assert!(
            said.contains("+15550000001") && said.contains("+15550000003"),
            "{said}"
        );
        assert!(
            !said.contains("+15550000002") && !said.contains("secret"),
            "{said}"
        );
        assert_eq!(made.folder, dir.path().join("agents/robin-hood"));
        assert_eq!(made.name, "Made", "the name as latch made it");
        assert_eq!(made.number, "+15550000003");
        let create = &creates(dir.path())[0];
        assert!(create.contains("--name=Robin Hood --line ln_"), "{create}");
        assert!(
            create.contains(
                "--greeting Hey! I'm Robin Hood, your new agent. You can text me here anytime."
            ),
            "{create}"
        );
        assert!(!made.folder.join(".plow/setup.json").exists());
        // The preselected number, taken by Enter, isn't always the same.
        let latch = fake_latch(dir.path());
        let picks: std::collections::HashSet<String> = (0..32)
            .map(|_| {
                choose_line(&latch, &mut &b"\n"[..], &mut Vec::new())
                    .unwrap()
                    .uid
            })
            .collect();
        assert_eq!(picks.len(), 2, "{picks:?}");
    }

    #[test]
    fn a_refused_number_lists_the_numbers_again_and_takes_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("fail"), "line_taken 2").unwrap();
        let (made, said) = run(dir.path(), "1\nRobin\n2\n");
        made.unwrap();
        assert!(said.contains("pick another"), "{said}");
        let creates = creates(dir.path());
        assert!(creates[0].contains("--line ln_1") && creates[1].contains("--line ln_3"));
        assert_ne!(key(&creates[0]), key(&creates[1]));
    }

    #[test]
    fn a_lost_create_is_sent_again_with_its_key_on_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("fail"), "outcome_unknown 5").unwrap();
        let (made, _) = run(dir.path(), "\nRobin\n");
        assert_eq!(made.unwrap_err().code.name, "outcome_unknown");
        // While another setup holds the folder, this one stops.
        let lock = fs::File::open(dir.path().join("agents/robin/.plow/setup.lock")).unwrap();
        lock.lock().unwrap();
        let (busy, _) = run(dir.path(), "\nrobin\ny\n");
        assert!(busy.unwrap_err().message.contains("another plow setup"));
        drop(lock);
        // An interrupted latch's temporary file is the person's to move aside.
        fs::write(dir.path().join("fail"), "credential_file_exists 2").unwrap();
        let (stuck, _) = run(dir.path(), "\nrobin\ny\n");
        assert!(stuck.unwrap_err().message.contains(".agent.env.latch-new"));
        // A line gone from the list keeps the key: the agent may exist.
        fs::write(dir.path().join("fail"), "no_such_line 2").unwrap();
        let (gone, _) = run(dir.path(), "\nrobin\ny\n");
        let gone = gone.unwrap_err();
        assert_eq!(gone.code.name, "outcome_unknown");
        assert!(
            gone.message.contains("your agent Robin"),
            "{}",
            gone.message
        );
        // Then no number is asked again: the same create, the same key, and
        // the handoff tells of the agent it made.
        let mut handed = Vec::new();
        make(
            &fake_latch(dir.path()),
            &dir.path().join("agents"),
            &mut &b"\nrobin\ny\n"[..],
            &mut Vec::new(),
            &mut |_, made, _| {
                handed.push(made);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(handed, [false]);
        // Its first session will deliver from each chat's first message.
        let receive = dir.path().join("agents/robin/.plow/claude/receive");
        let records = fs::read_dir(receive).unwrap().flatten();
        let records: Vec<_> = records
            .map(|entry| fs::read_to_string(entry.path()).unwrap())
            .collect();
        assert_eq!(records, [r#"{"cursors":{}}"#]);
        let creates = creates(dir.path());
        assert_eq!(creates.len(), 4);
        assert!(creates.iter().all(|create| *create == creates[0]));
    }

    #[test]
    fn the_number_comes_first_and_its_persona_is_the_name_offered() {
        let dir = tempfile::tempdir().unwrap();
        let (made, said) = run(dir.path(), "1\n\n");
        assert_eq!(made.unwrap().folder, dir.path().join("agents/cypress"));
        let listed = said.find("1) +15550000001  Cypress\n").expect(&said);
        let asked = said.find("Name your agent [Cypress]: ").expect(&said);
        assert!(listed < asked, "{said}");
        assert!(
            said.contains("2) +15550000003\n"),
            "an unnamed line: {said}"
        );
        assert!(!said.contains("will show"), "{said}");
        assert!(creates(dir.path())[0].contains("--name=Cypress --line ln_1"));

        // Another name is the agent's, and texts still show the persona's.
        let (made, said) = run(dir.path(), "1\nRobin\n");
        assert_eq!(made.unwrap().folder, dir.path().join("agents/robin"));
        assert!(
            said.ends_with("Texts from +15550000001 will show the name Cypress.\n"),
            "{said}"
        );
        assert!(creates(dir.path())[1].contains("--name=Robin --line ln_1"));

        // An unnamed line offers the usual name.
        let (made, said) = run(dir.path(), "2\n\n");
        assert_eq!(made.unwrap().folder, dir.path().join("agents/agent"));
        assert!(said.contains("Name your agent [Agent]: "), "{said}");
        assert!(!said.contains("will show"), "{said}");
    }

    #[test]
    fn with_no_number_free_an_agent_already_made_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("agents/robin/.plow/agent.env");
        fs::create_dir_all(env.parent().unwrap()).unwrap();
        fs::write(&env, "PLOW_AGENT_TOKEN=old\n# plow-agent-uid: u1\n").unwrap();
        fs::write(dir.path().join("full"), "").unwrap();
        let (made, _) = run(dir.path(), "Robin\ny\n");
        assert_eq!(made.unwrap().name, "Robin");
        // A new one needs a number.
        let (made, _) = run(dir.path(), "Sam\n");
        assert!(made.unwrap_err().message.contains("no free number"));
    }

    #[test]
    fn an_existing_folder_is_asked_about_and_its_credential_kept() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("agents/robin/.plow/agent.env");
        fs::create_dir_all(env.parent().unwrap()).unwrap();
        fs::write(&env, "PLOW_AGENT_TOKEN=old\n# plow-agent-uid: u1\n").unwrap();

        let (made, said) = run(dir.path(), "\nRobin\nn\nSam\n");
        assert!(said.contains("robin already exists. Use it?"), "{said}");
        assert_eq!(made.unwrap().folder, dir.path().join("agents/sam"));

        let (made, _) = run(dir.path(), "\nRobin\ny\n");
        let made = made.unwrap();
        assert_eq!(made.name, "Robin");
        assert_eq!(creates(dir.path()).len(), 1, "only Sam's");

        // A link where the pending create goes is replaced; one where the
        // lock goes is refused. Either way its target is untouched.
        let outside = dir.path().join("outside");
        fs::write(&outside, "not json").unwrap();
        for (name, file, succeeds) in [("Tom", "setup.json", true), ("Ann", "setup.lock", false)] {
            let home = dir.path().join("agents").join(slug(name)).join(".plow");
            fs::create_dir_all(&home).unwrap();
            std::os::unix::fs::symlink(&outside, home.join(file)).unwrap();
            let (made, _) = run(dir.path(), &format!("\n{name}\ny\n"));
            assert_eq!(made.is_ok(), succeeds, "{file}");
            assert_eq!(fs::read_to_string(&outside).unwrap(), "not json");
        }
        assert_eq!(
            fs::read_to_string(&env).unwrap(),
            "PLOW_AGENT_TOKEN=old\n# plow-agent-uid: u1\n"
        );
    }
}
