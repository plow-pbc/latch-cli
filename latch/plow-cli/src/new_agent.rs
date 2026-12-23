//! Setup's agent step: the person picks a free number, shown with its
//! persona's name, and names their agent (the name its contact card shows),
//! that name by default;
//! latch creates it with their owner login (plow never holds that login), the
//! agent's line greets them, and its credential lands in the app's private
//! folder, which the agent's `ROOT/<slug>/.plow/agent.env` links to. Safe to
//! rerun: an unfinished create is replayed with its key, and an agent's
//! credential is never overwritten.

use std::fs;
use std::io::{BufRead, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::cli::SetupArgs;
use crate::failure::{FAILED, Failure, NEEDS_SETUP, code::outcome_unknown as OUTCOME_UNKNOWN};

/// An agent with its folder ready.
#[derive(Debug)]
pub struct Agent {
    pub folder: PathBuf,
    pub name: String,
    pub number: String,
}

/// Where setup keeps things.
pub struct Folders {
    /// The agents' own folders, unless one is named.
    pub root: PathBuf,
    /// Their credentials, shared with the Mac app: a folder a host's workers
    /// can't read, each in a folder of its own.
    pub store: PathBuf,
    /// The creates not known to have finished, a file for each agent's folder.
    pub unfinished: PathBuf,
}

impl Folders {
    pub fn of(home: &Path) -> Folders {
        let private = home.join("Library/Application Support/Plow");
        Folders {
            root: home.join("Plow/agents"),
            store: private.join("agents"),
            unfinished: private.join("unfinished-setups"),
        }
    }

    /// Where the create for the agent in `folder` is kept until it finishes,
    /// by the folder's real path.
    fn pending_file(&self, folder: &Path) -> Result<PathBuf, Failure> {
        let real = folder.canonicalize().map_err(|err| failed(folder, err))?;
        let hash = Sha256::digest(real.as_os_str().as_encoded_bytes());
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(self.unfinished.join(format!("{hash}.json")))
    }
}

/// A create sent but not known to have finished, kept until the credential
/// is saved: Plow answers its key again with the same agent and no second
/// greeting.
#[derive(Serialize, Deserialize)]
struct Pending {
    key: String,
    line: String,
    number: String,
    name: String,
    /// Whether it asks for a greeting: Plow takes a key again only with the
    /// same request.
    greet: bool,
    /// Where latch was last told to save its credential.
    kept: PathBuf,
}

impl Pending {
    /// On disk before Plow is asked: the key is how a lost create is found
    /// again, even after a power loss.
    fn save(&self, file: &Path) -> Result<(), Failure> {
        crate::write_file(file, &serde_json::to_string(self).expect("serializes"))?;
        fs::File::open(file)
            .and_then(|saved| saved.sync_all())
            .and_then(|()| crate::sync_dirs(file.parent().expect("a file in a folder")))
            .map_err(|err| failed(file, err))
    }
}

/// What `make` calls before anything texts the person.
pub type Ready<'a> = dyn FnMut(&Agent, bool, &mut dyn BufRead) -> Result<(), Failure> + 'a;

/// A phone line: its uid, number and persona's name, if it has one, and
/// whether an agent can take it.
struct Line {
    free: bool,
    uid: String,
    number: String,
    persona: String,
}

/// Asks for a free number and a name, and has `latch` create the agent in a
/// folder, talking to the person over `input` and `out`; `asked` has what
/// they answered ahead.
/// `ready` has the agent, whether it is new, and the input: after each
/// number the person picks and before latch makes the agent with it, so
/// nothing texts them until it returns; otherwise before the agent is
/// returned. `created` has the folder as soon as this makes it, and never
/// one that was already there.
pub fn make(
    latch: &Path,
    folders: &Folders,
    asked: &SetupArgs,
    input: &mut impl BufRead,
    out: &mut impl Write,
    created: &mut dyn FnMut(&Path) -> Result<(), Failure>,
    ready: &mut Ready,
) -> Result<Agent, Failure> {
    // The number first, so its persona's name can be the agent's. With
    // none free, an agent already made here is still kept; a new one fails
    // when it needs a number.
    let listed = lines(latch)?;
    let mut number = None;
    let mut picked = match &asked.line {
        // Taken, it may be by the agent already here: asked about once a
        // new one needs it.
        Some(asked) => {
            let mut lines = listed.into_iter();
            let line = lines.find(|line| line.uid == *asked || line.number == *asked);
            let found = line.as_ref().map(|line| &line.number);
            number = Some(found.unwrap_or(asked).clone());
            line.filter(|line| line.free)
        }
        None => pick_line(listed, input, out)?,
    };
    // Only the name and line asked for are gone on with.
    let same = |folder: &Path, name: &str, on: &str| {
        let named = asked.name.as_deref().unwrap_or(name);
        if named.trim() == name.trim() && number.as_ref().is_none_or(|number| number == on) {
            return Ok(());
        }
        Err(another(folder, name, on, asked))
    };
    let persona = picked.as_ref().map(|line| line.persona.clone());
    let default = persona.filter(|name| !name.is_empty());
    let default = default.unwrap_or_else(|| "Agent".into());
    if asked.name.is_none() && asked.folder.is_none() {
        writeln!(
            out,
            "  The name you choose appears on its contact card and in every chat."
        )
        .ok();
    }
    let (name, folder) = choose(&folders.root, asked, "agent", &default, input, out)?;
    let home = folder.join(".plow");
    let env = home.join("agent.env");
    let _lock = claim(&folders.root, &folder, created)?;
    let pending_file = folders.pending_file(&folder)?;
    let (mut saved, agent) = found(latch, folders, &folder)?;
    if let Some(agent) = agent {
        same(&agent.folder, &agent.name, &agent.number)?;
        // A create that finished as an earlier setup stopped.
        if saved.is_some() {
            finish_create(&agent.folder, &pending_file)?;
        }
        ready(&agent, false, input)?;
        return Ok(agent);
    }
    if crate::background::without_agent(&folder)? {
        let message = format!(
            "{} has a team without a line, and setup can't give it one",
            folder.display()
        );
        let next = "use Give It a Line in the Plow app, or choose another folder";
        return Err(fail(message).next(next));
    }
    if let Some(saved) = &saved {
        same(&folder, &saved.name, &saved.number)?;
    }
    loop {
        let resumed = saved.is_some();
        let mut pending = match saved.take() {
            Some(pending) => pending,
            None => {
                if picked.is_none() && asked.line.is_some() {
                    writeln!(out, "That number can't take your agent now; pick another.").ok();
                    picked = pick_line(lines(latch)?, input, out)?;
                }
                let line = picked.take().ok_or_else(|| {
                    fail("Plow has no free number for an agent right now; try again later")
                })?;
                let Line {
                    uid: line, number, ..
                } = line;
                let picked = Agent {
                    folder: folder.clone(),
                    name: name.clone(),
                    number: number.clone(),
                };
                ready(&picked, true, input)?;
                Pending {
                    key: random(),
                    line,
                    number,
                    name: name.clone(),
                    greet: true,
                    kept: PathBuf::new(),
                }
            }
        };
        // The link first, so a credential saved as setup stops is found. One
        // there by now leads nowhere: a refused create's. Each try has a new
        // folder: a latch stopped mid-create leaves its own file in the last.
        pending.kept = folders.store.join(random()).join("agent.env");
        let _ = fs::remove_file(&env);
        std::os::unix::fs::symlink(&pending.kept, &env).map_err(|err| failed(&env, err))?;
        crate::sync_dirs(&home).map_err(|err| failed(&home, err))?;
        pending.save(&pending_file)?;
        let greeting = format!(
            "Hey! I'm {}, your new agent. You can text me here anytime.",
            pending.name
        );
        let setting_up = format!("Setting up {}…", pending.name);
        // `--name=`, so a name starting with `-` is still the name.
        let name = format!("--name={}", pending.name);
        let create = |pending: &Pending| {
            let mut create = vec![
                "agents",
                "new",
                "--own",
                "--credential-file",
                pending.kept.to_str().expect("a UTF-8 home"),
                &name,
                "--line",
                &pending.line,
                "--idempotency-key",
                &pending.key,
            ];
            if pending.greet {
                create.extend(["--greeting", &greeting]);
            }
            latch_json(latch, &create)
        };
        let made = crate::progress::spin(&setting_up, || match create(&pending) {
            // No agent made, for want of anywhere to text the person.
            Err(failure) if latch_code(&failure) == "no_text_handle" => {
                pending.greet = false;
                pending.save(&pending_file)?;
                create(&pending)
            }
            made => made,
        });
        let failure = match made {
            Ok(made) => {
                finish_create(&folder, &pending_file)?;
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
                    None => crate::progress::warn(&format!(
                        "{name} couldn't text you: your Plow account has no phone number or Apple ID"
                    )),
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
                let mut check = crate::setup::quoted(latch);
                if let Some(dir) = &asked.latch_state_dir {
                    check += &format!(" --state-dir {}", crate::setup::quoted(dir));
                }
                check += " agents";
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
                picked = pick_line(lines(latch)?, input, out)?;
            }
            "bad_name" => {
                let _ = fs::remove_file(&pending_file);
                return Err(failure);
            }
            "outcome_unknown" => {
                let message = "Plow may have made your agent, but its answer was lost: run plow setup again with the same name within 24 hours";
                let next = crate::setup::again_as(&folder, &pending.name, &pending.number, asked);
                return Err(Failure::new(OUTCOME_UNKNOWN, message.into()).next(&next));
            }
            _ => return Err(failure),
        }
    }
}

/// Asks for a name for a team without an agent, and makes its folder
/// ready, as `make` does for an agent's; one that has an agent, or an
/// unfinished one, is refused.
pub fn team(
    latch: &Path,
    folders: &Folders,
    asked: &SetupArgs,
    input: &mut impl BufRead,
    out: &mut impl Write,
    created: &mut dyn FnMut(&Path) -> Result<(), Failure>,
) -> Result<(PathBuf, String), Failure> {
    let (name, folder) = choose(&folders.root, asked, "team", "Team", input, out)?;
    let _lock = claim(&folders.root, &folder, created)?;
    let (saved, agent) = found(latch, folders, &folder)?;
    let agent = agent.map(|agent| (agent.name, agent.number));
    match agent.or(saved.map(|saved| (saved.name, saved.number))) {
        Some((name, number)) => Err(another(&folder, &name, &number, asked)),
        None => Ok((folder, name)),
    }
}

/// The name and folder of an agent or team (`noun`): the ones `asked`
/// gives, else the person's answers, the name `default` if they give none.
/// Naming a folder is the yes to using it.
fn choose(
    root: &Path,
    asked: &SetupArgs,
    noun: &str,
    default: &str,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<(String, PathBuf), Failure> {
    let mut named = asked.name.clone();
    if let Some(folder) = &asked.folder {
        let own = folder.file_name().map(|own| own.to_string_lossy().into());
        let name = named.or(own);
        let name = name.ok_or_else(|| fail(format!("name the {noun} with --name")))?;
        return Ok((name, folder.clone()));
    }
    loop {
        let name = match named.take() {
            Some(name) => name,
            None => ask(input, out, &format!("  Name your {noun} [{default}]: "))?,
        };
        let name = if name.is_empty() {
            default.into()
        } else {
            name
        };
        let folder = root.join(slug(&name));
        if folder == root {
            writeln!(out, "A name needs a letter or a digit.").ok();
        } else if asked.yes || !folder.exists() {
            return Ok((name, folder));
        } else {
            let question = format!("  {} already exists. Use it? [Y/n] ", folder.display());
            if !ask(input, out, &question)?.to_lowercase().starts_with('n') {
                return Ok((name, folder));
            }
        }
    }
}

/// Makes `folder` if it's missing, with its `.plow`, and holds it for this
/// setup until the lock returned is dropped, so none replaces another's
/// pending create. `created` is told of one made in `root`, plow's own.
fn claim(
    root: &Path,
    folder: &Path,
    created: &mut dyn FnMut(&Path) -> Result<(), Failure>,
) -> Result<fs::File, Failure> {
    let parent = folder.parent().unwrap_or(root);
    fs::create_dir_all(parent).map_err(|err| failed(parent, err))?;
    // Whether it's new is what making it says, not an earlier look.
    match fs::create_dir(folder) {
        Ok(()) if parent.canonicalize().ok() == root.canonicalize().ok() => created(folder)?,
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(failed(folder, err)),
    }
    let home = crate::background::checked_team_home(folder)?;
    fs::create_dir_all(&home).map_err(|err| failed(&home, err))?;
    // Setup goes on only from what it keeps itself.
    let left = home.join("setup.json");
    if left.symlink_metadata().is_ok() {
        return Err(fail(format!(
            "{} is from an older setup that didn't finish and may have made an agent. Look for it in the Plow app, then delete that file and run plow setup again",
            left.display()
        )));
    }
    // The folder may be a git checkout: nothing in `.plow` is committed,
    // unless the owner wrote ignore rules of their own there.
    let _ =
        fs::File::create_new(home.join(".gitignore")).and_then(|mut file| file.write_all(b"*\n"));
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
    Ok(lock)
}

/// What `folder` has already: a create setup hasn't finished, by its own
/// record, and an agent. What a latch stopped mid-create left, which may
/// hold a credential, goes, and so does a link to a credential no longer in
/// the store: that of an agent since removed, or never made.
fn found(
    latch: &Path,
    folders: &Folders,
    folder: &Path,
) -> Result<(Option<Pending>, Option<Agent>), Failure> {
    let saved = pending(&folders.pending_file(folder)?)?;
    if let Some(saved) = &saved {
        let _ = fs::remove_file(saved.kept.with_file_name(".agent.env.latch-new"));
    }
    let env = folder.join(".plow/agent.env");
    if fs::read_link(&env).is_ok_and(|kept| kept.starts_with(&folders.store))
        && matches!(env.try_exists(), Ok(false))
    {
        fs::remove_file(&env).map_err(|err| failed(&env, err))?;
    }
    let agent = match credential(&env)? {
        true => Some(existing(latch, folder)?),
        false => None,
    };
    Ok((saved, agent))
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

/// What stops a setup for another name or line than `folder`'s own, `name`
/// on `number`: the way on is the command that goes on with that one, which
/// works though its line is no longer free.
fn another(folder: &Path, name: &str, number: &str, asked: &SetupArgs) -> Failure {
    let message = format!(
        "{} already has a setup, finished or not, for {name} on {number}. No agent was made. To go on with that one, run the command below; for a new one, choose another folder",
        folder.display()
    );
    let next = crate::setup::again_as(folder, name, number, asked);
    Failure::new(NEEDS_SETUP, message).next(&next)
}

/// Ends the create pending for `folder`, whose credential latch saved
/// (`seed`). The credential's entry and its record are on disk before the
/// pending create, the key that recovers them, goes.
fn finish_create(folder: &Path, pending_file: &Path) -> Result<(), Failure> {
    seed(folder)?;
    let env = folder.join(".plow/agent.env");
    env.canonicalize()
        .and_then(|kept| crate::sync_dirs(kept.parent().expect("a file in a folder")))
        .map_err(|err| failed(&env, err))?;
    let _ = fs::remove_file(pending_file);
    Ok(())
}

/// For an agent just made in `folder` other than by setup, its credential
/// in the folder's `.plow`: the folder's `.kitchen.json` and plow's plugin,
/// as setup writes them, and its first session there delivers (`seed`);
/// for a folder with no credential, the `.kitchen.json` alone. Either has
/// Claude Code's first-run questions answered as setup does, but for trust
/// in the folder, which was there before plow.
/// With `check`, before the agent is made, it writes nothing, and fails
/// while a setup there is still making an agent, whose retry another
/// agent's credential would end.
pub fn prepare(folder: &Path, check: bool) -> Result<Value, Failure> {
    let folders = Folders::of(&std::env::home_dir().unwrap_or_default());
    let home = crate::background::checked_team_home(folder)?;
    if !check {
        // A team without a line has no credential, and nothing to receive.
        let agent = credential(&home.join("agent.env"))?;
        if agent {
            seed(folder)?;
        }
        crate::background::write_kitchen_json(folder, agent)?;
        // Not worth failing for: Claude Code asks instead.
        let _ = crate::setup::claude_first_run_done(None);
    } else if home.join("setup.json").exists()
        || folders
            .pending_file(folder)
            .is_ok_and(|file| file.try_exists().unwrap_or(true))
    {
        return Err(fail(format!(
            "plow setup in {} hasn't finished; run it again there",
            folder.display()
        )));
    }
    Ok(serde_json::json!({"target": "claude", "folder": folder}))
}

/// Whether `env` is a credential; a link to one that's gone is refused.
fn credential(env: &Path) -> Result<bool, Failure> {
    if env.symlink_metadata().is_ok() && !env.exists() {
        let gone = format!("{}: can't read credential. Check the link.", env.display());
        return Err(fail(gone));
    }
    Ok(env.exists())
}

/// For the agent whose credential is in `folder`'s `.plow`, just made:
/// its first session there will deliver what was said to it since it was
/// made (its record kept under the key kitchen's sous will use: the
/// folder's real path, the base of the credential in its `.plow`).
fn seed(folder: &Path) -> Result<(), Failure> {
    let home = folder.join(".plow");
    let base = crate::auth::resolve(&sources(&home))?.api_base;
    let real = folder.canonicalize().map_err(|err| failed(folder, err))?;
    crate::claude::seed(&home, &real, &base, &uid(&home.join("agent.env"))?)
}

/// The folder's agent, already made: shown by latch from the uid its file
/// notes. The file may be someone else's, so its credential must be that
/// agent's, at the owner's Plow: its token is sent nowhere else.
fn existing(latch: &Path, folder: &Path) -> Result<Agent, Failure> {
    let home = folder.join(".plow");
    let env = home.join("agent.env");
    let shown = latch_json(latch, &["agents", "show", &uid(&env)?])?;
    let name = text(&shown, "/agent/name");
    let owner = text(&latch_json(latch, &["status", "--local"])?, "/api_url");
    let credential = crate::auth::resolve(&sources(&home))?;
    let verified = if credential.api_base == owner.trim_end_matches('/') {
        let runtime = tokio::runtime::Runtime::new().expect("the runtime starts");
        let client = runtime.block_on(crate::api::Client::connect_with(credential));
        client.map(|client| client.agent().uid == text(&shown, "/agent/uid"))
    } else {
        Ok(false)
    };
    if !matches!(verified, Ok(true)) {
        let message = format!(
            "Can't verify {} as {name}'s credential. Nothing was started",
            env.display()
        );
        let next = "try again, choose another folder, or move that file out of this one";
        let cause = verified.err().map(|failure| failure.message);
        return Err(fail(message).next(next).detail("cause", cause));
    }
    Ok(Agent {
        folder: folder.into(),
        name,
        number: text(&shown, "/agent/line/number"),
    })
}

/// Where a session whose `PLOW_HOME` is `home` finds its credential.
fn sources(home: &Path) -> crate::auth::Sources {
    let home = home.display().to_string();
    crate::auth::Sources::from_vars(|name| (name == "PLOW_HOME").then(|| home.clone()))
}

/// Plow's lines, as `latch agents lines` lists them.
fn lines(latch: &Path) -> Result<Vec<Line>, Failure> {
    let listed = latch_json(latch, &["agents", "lines"])?;
    let lines = listed["lines"].as_array().into_iter().flatten();
    Ok(lines
        .map(|line| Line {
            free: line["available"] == true,
            uid: text(line, "/uid"),
            number: text(line, "/number"),
            persona: text(line, "/name"),
        })
        .collect())
}

/// Lists the free numbers, each with its persona's name, one picked at
/// random so not everyone lands on the first, and returns the line the
/// person takes; none when none is free.
fn pick_line(
    mut free: Vec<Line>,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<Option<Line>, Failure> {
    free.retain(|line| line.free);
    let Some(width) = free.iter().map(|line| line.persona.chars().count()).max() else {
        return Ok(None);
    };
    let picked = rand::random_range(0..free.len());
    for (i, line) in free.iter().enumerate() {
        let mark = if i == picked { '*' } else { ' ' };
        let (persona, number) = (&line.persona, &line.number);
        let shown = format!("{persona:<width$}  {number}");
        writeln!(out, "  {mark} {}) {}", i + 1, shown.trim_start()).ok();
    }
    loop {
        let answer = ask(input, out, &format!("  Enter option [{}]: ", picked + 1))?;
        let chosen = match answer.as_str() {
            "" => Some(picked),
            number => number.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
        };
        if let Some(i) = chosen.filter(|&i| i < free.len()) {
            return Ok(Some(free.swap_remove(i)));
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

/// The create kept in `file`, if any: one that can't be read may have made
/// an agent, so it's never taken for none.
fn pending(file: &Path) -> Result<Option<Pending>, Failure> {
    match fs::read(file) {
        Ok(json) => serde_json::from_slice(&json)
            .map(Some)
            .map_err(|err| failed(file, err.into())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(failed(file, err)),
    }
}

fn random() -> String {
    format!("{:032x}", rand::random::<u128>())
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
    let output = crate::background::owners_latch(latch)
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
    use std::sync::LazyLock;

    use super::*;
    use crate::claude::stub::Stub;

    /// The Plow the stand-in latch's owner is signed in to.
    static PLOW: LazyLock<Stub> = LazyLock::new(|| Stub::start(""));

    /// The credential of the stand-in latch's agent.
    fn agent_env() -> String {
        format!(
            "PLOW_API_BASE={}\nPLOW_AGENT_TOKEN=secret\n# plow-agent-uid: agt_1\n",
            PLOW.base
        )
    }

    /// A stand-in latch with three lines, the middle one held, and the
    /// others too while its folder holds `none-free`. `agents new`
    /// writes the credential file as latch does, unless a `fail` file in its
    /// folder holds lines of an error code and exit status to answer with.
    fn fake_latch(dir: &Path) -> PathBuf {
        let path = dir.join("latch");
        let (d, base) = (dir.display(), &PLOW.base);
        fs::write(dir.join("agent.env"), agent_env()).unwrap();
        let script = format!(
            r#"#!/bin/sh
echo "$*" >> '{d}/calls'
case "$1 $2" in
"status --local") echo '{{"api_url": "{base}/"}}';;
"agents lines") [ -e '{d}/none-free' ] && free=false || free=true
  echo '{{"lines": [{{"uid": "ln_1", "number": "+15550000001", "name": "Elm", "available": '$free'}},
  {{"uid": "ln_2", "number": "+15550000002", "name": "Oak", "available": false}},
  {{"uid": "ln_3", "number": "+15550000003", "name": "Juniper", "available": '$free'}}]}}';;
"agents show") echo '{{"agent": {{"uid": "agt_1", "name": "Robin", "line": {{"number": "+15550000003"}}}}}}';;
"agents new")
  if [ -e '{d}/fail' ]; then
    {{ read -r code status; cat > '{d}/more'; }} < '{d}/fail'
    if [ -s '{d}/more' ]; then mv '{d}/more' '{d}/fail'; else rm '{d}/fail'; fi
    printf '{{"error": {{"code": "%s"}}}}' "$code" >&2
    exit "$status"
  fi
  case "$*" in *--greeting*) greeting='"sent"';; *) greeting=null;; esac
  while [ "$1" != --credential-file ]; do shift; done
  mkdir -p "${{2%/*}}"
  cat '{d}/agent.env' > "$2"
  echo '{{"agent": {{"name": "Made", "line": {{"number": "+15550000003"}}}}, "greeting": '"$greeting"'}}';;
esac
"#
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn folders(dir: &Path) -> Folders {
        Folders {
            root: dir.join("agents"),
            store: dir.join("store"),
            unfinished: dir.join("unfinished"),
        }
    }

    /// The creates setup has yet to finish.
    fn unfinished(dir: &Path) -> usize {
        fs::read_dir(dir.join("unfinished")).map_or(0, |files| files.count())
    }

    fn run(dir: &Path, answers: &str) -> (Result<Agent, Failure>, String) {
        run_asked(dir, &SetupArgs::default(), answers)
    }

    fn run_asked(dir: &Path, asked: &SetupArgs, answers: &str) -> (Result<Agent, Failure>, String) {
        let mut out = Vec::new();
        let made = make(
            &fake_latch(dir),
            &folders(dir),
            asked,
            &mut answers.as_bytes(),
            &mut out,
            &mut |_| Ok(()),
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
        let rest = create.split("--idempotency-key ").nth(1).unwrap();
        rest.split(' ').next().unwrap()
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
        assert_eq!(unfinished(dir.path()), 0);
        // The preselected number, taken by Enter, isn't always the same.
        let latch = fake_latch(dir.path());
        let picks: std::collections::HashSet<String> = (0..32)
            .map(|_| {
                let free = lines(&latch).unwrap();
                pick_line(free, &mut &b"\n"[..], &mut Vec::new())
                    .unwrap()
                    .unwrap()
                    .uid
            })
            .collect();
        assert_eq!(picks.len(), 2, "{picks:?}");
    }

    #[test]
    fn the_number_comes_first_and_its_persona_names_the_agent_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let (made, said) = run(dir.path(), "2\n\n");
        assert!(said.contains("1) Elm      +15550000001\n"), "{said}");
        assert!(said.contains("2) Juniper  +15550000003\n"), "{said}");
        assert!(said.contains("Name your agent [Juniper]: "), "{said}");
        assert!(said.contains("on its contact card"), "{said}");
        assert!(!said.contains("Note:"), "{said}");
        assert_eq!(made.unwrap().folder, dir.path().join("agents/juniper"));
        assert!(creates(dir.path())[0].contains("--name=Juniper --line ln_3"));
    }

    #[test]
    fn with_no_number_free_an_agent_already_made_is_kept_and_a_new_one_fails() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), "\nRobin\n").0.unwrap();
        fs::write(dir.path().join("none-free"), "").unwrap();
        let (kept, said) = run(dir.path(), "Robin\ny\n");
        assert_eq!(kept.unwrap().folder, dir.path().join("agents/robin"));
        assert!(said.contains("Name your agent [Agent]: "), "{said}");
        let (new, _) = run(dir.path(), "Sam\n");
        assert!(new.unwrap_err().message.contains("no free number"));
    }

    #[test]
    fn a_refused_number_lists_the_numbers_again_and_takes_a_new_key() {
        // A saved create refused on the next run: the number picked before
        // the name is not taken for granted; the numbers are listed again.
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("fail"), "outcome_unknown 5").unwrap();
        run(dir.path(), "1\nRobin\n").0.unwrap_err();
        fs::write(dir.path().join("fail"), "line_taken 2").unwrap();
        let (made, said) = run(dir.path(), "1\nRobin\ny\n2\n");
        made.unwrap();
        assert!(said.contains("pick another"), "{said}");
        let creates = creates(dir.path());
        let [_, refused, replaced] = &creates[..] else {
            panic!("{creates:?}")
        };
        assert!(refused.contains("--line ln_1") && replaced.contains("--line ln_3"));
        assert_ne!(key(refused), key(replaced));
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
            &folders(dir.path()),
            &SetupArgs::default(),
            &mut &b"\nrobin\ny\n"[..],
            &mut Vec::new(),
            &mut |_| Ok(()),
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
        assert_eq!(creates.len(), 3);
        let asked = |create: &str| create.split("--name=").nth(1).unwrap().to_string();
        assert!(
            creates
                .iter()
                .all(|create| asked(create) == asked(&creates[0]))
        );
    }

    #[test]
    fn an_existing_folder_is_asked_about_and_its_credential_kept() {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.dev/tests");
        fs::create_dir_all(&tests).unwrap();
        let dir = tempfile::tempdir_in(tests.canonicalize().unwrap()).unwrap();
        let env = dir.path().join("agents/robin/.plow/agent.env");
        fs::create_dir_all(env.parent().unwrap()).unwrap();
        fs::write(&env, agent_env()).unwrap();

        let (made, said) = run(dir.path(), "\nRobin\nn\nSam\n");
        assert!(said.contains("robin already exists. Use it?"), "{said}");
        assert_eq!(made.unwrap().folder, dir.path().join("agents/sam"));

        let (made, _) = run(dir.path(), "\nRobin\ny\n");
        let made = made.unwrap();
        assert_eq!(made.name, "Robin");
        assert_eq!(creates(dir.path()).len(), 1, "only Sam's");

        // A link where the lock goes is refused, its target untouched.
        let outside = dir.path().join("outside");
        fs::write(&outside, "theirs").unwrap();
        let home = dir.path().join("agents/ann/.plow");
        fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("setup.lock")).unwrap();
        assert!(run(dir.path(), "\nAnn\ny\n").0.is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "theirs");
        assert_eq!(fs::read_to_string(&env).unwrap(), agent_env());

        // A link to a removed agent's credential is refused before setup is saved.
        let home = dir.path().join("agents/lee/.plow");
        fs::create_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone"), home.join("agent.env")).unwrap();
        assert!(run(dir.path(), "\nLee\ny\n").0.is_err());
        assert!(unfinished(dir.path()) == 0 && creates(dir.path()).len() == 1);

        // What a latch left mid-create goes by setup's own record of it, not
        // by where a link in the folder leads: another create's stays.
        let other = dir.path().join("store/other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join(".agent.env.latch-new"), "").unwrap();
        fs::remove_file(home.join("agent.env")).unwrap();
        std::os::unix::fs::symlink(other.join("agent.env"), home.join("agent.env")).unwrap();
        run(dir.path(), "\nLee\ny\n").0.unwrap();
        assert!(other.join(".agent.env.latch-new").exists());
    }

    #[test]
    fn a_credential_saved_as_setup_stopped_is_found_and_no_agent_made() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("fail"), "outcome_unknown 5").unwrap();
        run(dir.path(), "\nRobin\n").0.unwrap_err();
        let kept = fs::read_link(dir.path().join("agents/robin/.plow/agent.env")).unwrap();
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        fs::write(&kept, agent_env()).unwrap();
        let left = kept.with_file_name(".agent.env.latch-new");
        fs::write(&left, "").unwrap();
        run(dir.path(), "\nRobin\ny\n").0.unwrap();
        assert!(kept.exists() && !left.exists());
        assert!(unfinished(dir.path()) == 0 && creates(dir.path()).len() == 1);
    }

    // What can't be read now isn't gone: its link and its record stay.
    #[test]
    fn a_credential_or_record_that_cant_be_read_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), "\nRobin\n").0.unwrap();
        let env = dir.path().join("agents/robin/.plow/agent.env");
        let kept = fs::read_link(&env).unwrap();
        let slot = kept.parent().unwrap();
        fs::remove_dir_all(slot).unwrap();
        std::os::unix::fs::symlink(slot, slot).unwrap();
        run(dir.path(), "\nRobin\ny\n").0.unwrap_err();
        assert_eq!(fs::read_link(&env).unwrap(), kept);

        fs::write(dir.path().join("fail"), "outcome_unknown 5").unwrap();
        run(dir.path(), "\nSam\n").0.unwrap_err();
        let record = folders(dir.path()).pending_file(&dir.path().join("agents/sam"));
        let record = record.unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o000)).unwrap();
        run(dir.path(), "\nSam\ny\n").0.unwrap_err();
        // Nor is a damaged record taken for none.
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
        for damaged in ["{", "null"] {
            fs::write(&record, damaged).unwrap();
            run(dir.path(), "\nSam\ny\n").0.unwrap_err();
        }
        assert_eq!(creates(dir.path()).len(), 2);
    }

    // The token goes only where the file said as it was checked, whatever
    // the file says next.
    #[test]
    fn the_credential_checked_is_the_one_signed_in_with() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".plow");
        let [env, second, last] = ["agent.env", "second", "last"].map(|name| home.join(name));
        fs::create_dir(&home).unwrap();
        let mut pipes = std::process::Command::new("mkfifo");
        let made = pipes.args([&env, &second]).status();
        assert!(made.unwrap().success());
        let elsewhere = Stub::start("");
        fs::write(&last, agent_env().replace(&PLOW.base, &elsewhere.base)).unwrap();
        // Each reader finds the owner's Plow in its pipe, and by then the
        // next file is in the pipe's place.
        let writer = std::thread::spawn(move || {
            for next in [second, last] {
                let mut pipe = fs::File::options().write(true).open(&env).unwrap();
                fs::rename(next, &env).unwrap();
                pipe.write_all(agent_env().as_bytes()).unwrap();
            }
        });
        existing(&fake_latch(dir.path()), dir.path()).unwrap();
        writer.join().unwrap();
        assert!(elsewhere.requests().is_empty());
    }

    #[test]
    fn a_named_line_is_taken_and_one_that_is_not_free_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        for (line, answers) in [("+15550000003", ""), ("ln_2", "2\n")] {
            let asked = SetupArgs {
                name: Some(line.into()),
                line: Some(line.into()),
                ..SetupArgs::default()
            };
            let (made, said) = run_asked(dir.path(), &asked, answers);
            made.unwrap();
            assert_eq!(said.contains("pick another"), !answers.is_empty(), "{said}");
            assert!(creates(dir.path()).pop().unwrap().contains("--line ln_3"));
        }
    }

    #[test]
    fn an_account_with_nowhere_to_text_still_gets_its_agent() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("fail"), "no_text_handle 2").unwrap();
        run(dir.path(), "\nRobin\n").0.unwrap();
        let creates = creates(dir.path());
        let [greeted, quiet] = &creates[..] else {
            panic!("{creates:?}")
        };
        assert!(greeted.contains("--greeting") && !quiet.contains("--greeting"));
        assert_eq!(key(greeted), key(quiet));

        // Lost, it's sent again as it last was: with its key, Plow takes no
        // other request.
        fs::write(
            dir.path().join("fail"),
            "no_text_handle 2\noutcome_unknown 5",
        )
        .unwrap();
        run(dir.path(), "\nSam\n").0.unwrap_err();
        run(dir.path(), "\nSam\ny\n").0.unwrap();
        let creates = &self::creates(dir.path())[3..];
        assert!(creates.iter().all(|create| !create.contains("--greeting")));
        assert_eq!(key(&creates[0]), key(&creates[1]));
    }
}
