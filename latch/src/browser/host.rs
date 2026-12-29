//! The host's side of `latch browser`: the `browser` operation.
//!
//! Each `open` starts a new session in a runtime of its own (`runtime.rs`):
//! a browser and worker on the engine `open` names, on its caller's own
//! profile for that engine (`profile.rs`), which outlives the session: the
//! agent's next session has its cookies and logins, never its tabs. One
//! session at a time runs on a profile; another `open` while it is live is
//! `profile_in_use`. Different agents' sessions share nothing: no cookies,
//! logins, tabs, downloads or dialogs.
//!
//! A session is reachable only with its id, which `open` returns once (128
//! random bits), and only by the caller that opened it: an id this caller
//! has no session for is `no_such_session`, another caller's is
//! `not_owner`, and nothing reaches the session either way. `sessions`
//! lists the caller's sessions without their ids. The audit holds a short
//! hash of an id, never the id. A session a host restart ended answers
//! `session_ended` for 7 days (`opened.rs`), so its caller opens another
//! rather than retry it.
//!
//! The audit record of each call holds what the worker reports (tab,
//! origin and path, snapshot, target ref and role, how it was resolved),
//! never page text or field values: `type` records the text's length and
//! sha256. What the gatekeeper judged is kept whole (`judged.rs`), so a
//! judged plan's typed values are in the record as written.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::transport::{RecvStream, SendStream};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, oneshot};

use super::judged;
use super::plan::Op;
use super::runtime::Runtime;
use super::session::Session;
use super::tags;
use super::terminal_browser;
use crate::audit::Timings;
use crate::failure::{Failure, code};
use crate::gate::Gate;
use crate::serve::Done;
use crate::state::to_hex;
use crate::vault::host::Vault;
use crate::vault::sites;
use crate::wire::{self, Response};

/// The most of an `eval` script the audit keeps, as with `exec` argv.
const MAX_SCRIPT_AUDIT: usize = 4096;
/// The largest file `upload` takes. An upload streams through files, never
/// memory, so this guards the host's and the session's disk.
const MAX_UPLOAD: u64 = 2 << 30;
/// How long a closing runtime may take before its worker is killed.
const CLOSING: Duration = Duration::from_secs(15);

tokio::task_local! {
    /// Where the request this task answers has spent its time so far.
    static PHASES: std::cell::RefCell<Timings>;
}

/// Adds `took` to the phase of the request this task answers that `pick`
/// chooses; outside one (the browser's own tests), nothing.
pub(super) fn add_time(pick: fn(&mut Timings) -> &mut Option<u64>, took: Duration) {
    let _ = PHASES.try_with(|phases| {
        let mut phases = phases.borrow_mut();
        let phase = pick(&mut phases);
        *phase = Some(phase.unwrap_or_default() + took.as_millis() as u64);
    });
}

/// Sleeps for `took`, waiting for the page: it counts as `settle_ms`.
pub(super) async fn settle_for(took: Duration) {
    let sleeping = Instant::now();
    tokio::time::sleep(took).await;
    add_time(|phases| &mut phases.settle_ms, sleeping.elapsed());
}

pub struct Browsers {
    state_dir: PathBuf,
    /// Every session's engine runs with no window (`serve --headless-browsers`).
    headless: bool,
    /// The host's live view, which shows pending handoffs.
    dashboard: std::sync::Mutex<Option<crate::dashboard::Dashboard>>,
    /// Tests only: whether the host has a screen, in place of the check.
    #[cfg(test)]
    pub(super) screen: Option<bool>,
    /// Tests only: how long a session may sit idle, in place of `IDLE`.
    #[cfg(test)]
    pub(super) idle: Option<std::time::Duration>,
    /// Open sessions, by id.
    sessions: Mutex<HashMap<String, Arc<Entry>>>,
    /// The profiles a session runs on, or is starting on.
    in_use: Arc<std::sync::Mutex<HashSet<PathBuf>>>,
    /// When this host started: when the sessions open before it ended.
    started: jiff::Timestamp,
    /// Browsers closing after their sessions ended, which nothing waits on
    /// but a host that is stopping.
    closing: std::sync::Mutex<tokio::task::JoinSet<()>>,
    pub(super) vault: Arc<Vault>,
    /// Plan requests under way, as `session/request`: a journal with no
    /// end reads as running while its request is here, else interrupted.
    running: std::sync::Mutex<HashSet<String>>,
    /// Tests only: the latch binary to start workers with, and local test
    /// origins read as the HTTPS sites they stand in for.
    #[cfg(test)]
    pub(super) test: Option<(PathBuf, Vec<(String, String)>)>,
    /// Tests only: the decision model's provider, in place of the host's.
    #[cfg(test)]
    pub(super) provider: Option<Arc<dyn crate::model::Provider>>,
}

/// Who a command comes from: the client key the gate verified, whether
/// Plow knows it as one of the owner's devices, and the gatekeeper's gate
/// its judged commands pass (none only for the browser's own tests).
#[derive(Clone, Copy)]
pub(super) struct Caller<'a> {
    pub(super) key: &'a str,
    pub(super) device: bool,
    pub(super) gate: Option<Gate<'a>>,
}

impl<'a> Caller<'a> {
    fn agent_intent(self) -> Option<&'a str> {
        match self.gate?.caller {
            crate::gate::Caller::Agent { intent, .. } => intent,
            _ => None,
        }
    }

    /// Whose browser profile its sessions run on: the principal its gate
    /// judges (an agent's uid, or the owner), and in the browser's own
    /// tests its key.
    fn principal(&self) -> String {
        match self.gate {
            Some(gate) => gate.caller.key().to_string(),
            None => self.key.to_string(),
        }
    }
}

/// A caller that is not one of the owner's devices, and is not judged: a
/// caller in tests of the browser itself.
impl<'a> From<&'a str> for Caller<'a> {
    fn from(key: &'a str) -> Self {
        Caller {
            key,
            device: false,
            gate: None,
        }
    }
}

/// One open session, and what the host knows about it between calls.
pub(super) struct Entry {
    /// Held for each worker call: a session's calls take turns.
    pub(super) session: Mutex<Session>,
    /// Held, shared, for the whole of each request, however many worker
    /// calls it makes (a `wait`, a plan): a close takes it whole, and so
    /// closes the browser only once every request under way has ended.
    calls: tokio::sync::RwLock<()>,
    pub(super) runtime: Arc<Runtime>,
    /// The key of the caller that opened the session.
    owner: String,
    /// A short hash of the session's id: what the audit records.
    pub(super) hash: String,
    /// The label from `open --task`, also shown when judging a login.
    task: Option<String>,
    /// When the session last had a call, and the site its page was on.
    seen: std::sync::Mutex<(Instant, Option<String>)>,
    /// One plan at a time. Keep the last goal reached for a later direct
    /// login, separate from the session label shown in listings and audits.
    pub(super) serial: Mutex<Option<String>>,
    /// The confirmations issued in this session, used or not.
    pub(super) confirmations: std::sync::Mutex<Vec<super::steps::Confirmation>>,
    /// The owner has the session (`handoff`): its other calls wait outside.
    handing: std::sync::atomic::AtomicBool,
    /// Re-read the opening request for each new Safari origin.
    safari_intent: Option<String>,
    /// Approved Safari origins or, for managed browsers, registrable sites.
    judged_sites: std::sync::Mutex<HashSet<String>>,
    /// The checkout an allowed card fill opened (`judged::Checkout`).
    pub(super) checkout: std::sync::Mutex<Option<judged::Checkout>>,
    /// The card numbers and identity secrets filled in this session: what
    /// the gatekeeper is shown masked.
    pub(super) masks: std::sync::Mutex<Vec<super::shown::Filled>>,
    /// The profile it runs on, until its browser has closed.
    profile: std::sync::Mutex<Option<InUse>>,
}

/// A profile a session runs on, or is starting on, until this is dropped.
struct InUse {
    set: Arc<std::sync::Mutex<HashSet<PathBuf>>>,
    profile: PathBuf,
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.set.lock().expect("in use lock").remove(&self.profile);
    }
}

impl Entry {
    pub(super) async fn fill_action(
        &self,
        browsers: &Browsers,
        args: &Value,
        goal: Option<&str>,
    ) -> Result<judged::Action, Failure> {
        let site = judged::site(browsers, self).await?;
        let task = goal.or(self.task.as_deref()).map(str::to_owned);
        Ok(judged::fill(browsers, args, site, task))
    }

    fn judgment_key(&self, url: &str) -> Option<String> {
        if self.runtime.ready["engine"] == "safari" {
            let url = url::Url::parse(url).ok()?;
            url.has_host().then(|| url.origin().ascii_serialization())
        } else {
            sites::site_of(url)
        }
    }

    /// Safari can move to a new origin between calls. Use the opening
    /// citation for both the requested destination and the page reached.
    pub(super) async fn check_safari(
        &self,
        browsers: &Browsers,
        gate: Option<Gate<'_>>,
        destination: Option<&str>,
        audit: &mut Map<String, Value>,
    ) -> Result<(), Failure> {
        let Some(mut gate) = gate else { return Ok(()) };
        if self.runtime.ready["engine"] != "safari" {
            return Ok(());
        }
        let page;
        let url = match destination {
            Some(url) => url,
            None => {
                page = judged::page(browsers, self).await?;
                &page.url
            }
        };
        let Some(origin) = self.judgment_key(url) else {
            return Ok(());
        };
        let sites = || self.judged_sites.lock().expect("judged sites lock");
        if !sites().contains(&origin) {
            if let crate::gate::Caller::Agent { intent, .. } = &mut gate.caller {
                *intent = self.safari_intent.as_deref();
            }
            let action = judged::safari(browsers, Some(url), false);
            judged::judge(Some(gate), action, &self.filled(), audit).await?;
            sites().insert(origin);
        }
        Ok(())
    }

    /// Check the captured page and the live one, since a read can span navigation.
    pub(super) async fn check_read(
        &self,
        browsers: &Browsers,
        gate: Option<Gate<'_>>,
        read: &Value,
        audit: &mut Map<String, Value>,
    ) -> Result<(), Failure> {
        let page = read.get("page").unwrap_or(read);
        if let Some(url) = page["url"].as_str().or_else(|| page["origin"].as_str()) {
            self.check_safari(browsers, gate, Some(url), audit).await?;
        }
        self.check_safari(browsers, gate, None, audit).await
    }

    /// The session's part of a call's audit record: its id hash, its task
    /// label and its engine.
    fn note(&self, audit: &mut Map<String, Value>) {
        audit.insert("session".into(), json!(self.hash));
        if let Some(task) = &self.task {
            audit.insert("task".into(), json!(task));
        }
        audit.insert("engine".into(), self.runtime.ready["engine"].clone());
    }

    /// Frees the session's profile for another: its browser has closed.
    fn free_profile(&self) {
        self.profile.lock().expect("profile lock").take();
    }

    /// The card numbers and identity secrets filled in this session.
    pub(super) fn filled(&self) -> Vec<super::shown::Filled> {
        self.masks.lock().expect("masks lock").clone()
    }

    /// The session's worker for one agent call: refused while the owner has
    /// the session, whenever the call was asked for.
    pub(super) async fn agent_session(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Session>, Failure> {
        let session = self.session.lock().await;
        if self.handing.load(Ordering::SeqCst) {
            return Err(super::handoff::handed_off());
        }
        Ok(session)
    }

    /// Starts a handoff; false if one is already under way.
    pub(super) fn begin_handoff(&self) -> bool {
        self.handing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    pub(super) fn end_handoff(&self) {
        self.handing.store(false, Ordering::SeqCst);
    }

    /// The start of the caller's key, as a pending handoff names it.
    pub(super) fn owner_hint(&self) -> String {
        self.owner.chars().take(12).collect()
    }
}

impl Browsers {
    pub fn new(state_dir: PathBuf, vault: Arc<Vault>, headless: bool) -> Self {
        // Handoffs and sessions end with the host: none is left in a new one.
        let _ = std::fs::remove_dir_all(super::handoff::folder(&state_dir));
        super::profile::reap(&state_dir);
        super::opened::prune(&state_dir);
        Browsers {
            state_dir,
            started: jiff::Timestamp::now(),
            headless,
            dashboard: Default::default(),
            #[cfg(test)]
            screen: None,
            #[cfg(test)]
            idle: None,
            sessions: Mutex::new(HashMap::new()),
            in_use: Default::default(),
            closing: Default::default(),
            vault,
            running: Default::default(),
            #[cfg(test)]
            test: None,
            #[cfg(test)]
            provider: None,
        }
    }

    pub(super) fn state_dir(&self) -> PathBuf {
        self.state_dir.clone()
    }

    pub(super) fn running(&self, request: &str, on: bool) {
        let mut running = self.running.lock().expect("running lock");
        if on {
            running.insert(request.to_string());
        } else {
            running.remove(request);
        }
    }

    pub(super) fn is_running(&self, request: &str) -> bool {
        self.running.lock().expect("running lock").contains(request)
    }

    /// Shows pending handoffs on `dashboard` from now on.
    pub fn show_on(&self, dashboard: crate::dashboard::Dashboard) {
        *self.dashboard.lock().expect("dashboard lock") = Some(dashboard);
    }

    /// Whether a person at this host could act in its browser windows.
    pub(super) fn screen(&self) -> bool {
        #[cfg(test)]
        if let Some(screen) = self.screen {
            return screen;
        }
        super::handoff::screen(self.headless)
    }

    /// Shows on the dashboard that a plan in session `hash` finished one
    /// step (`shown`, as its answer has it).
    pub(super) fn progress(&self, hash: &str, request: &str, shown: &Value) {
        if let Some(dashboard) = &*self.dashboard.lock().expect("dashboard lock") {
            dashboard.progress(hash, request, shown);
        }
    }

    /// Shows the pending handoffs in the log, and on the dashboard.
    pub(super) fn notice_handoffs(&self) {
        let lines: Vec<String> = super::handoff::pending(&self.state_dir)
            .iter()
            .map(super::handoff::line)
            .collect();
        for line in &lines {
            crate::log::log(line);
        }
        if let Some(dashboard) = &*self.dashboard.lock().expect("dashboard lock") {
            dashboard.notices(lines);
        }
    }

    /// The decision model for one request.
    pub(super) fn model(&self) -> crate::model::Model {
        #[cfg(test)]
        if let Some(provider) = &self.provider {
            return crate::model::Model::new(Box::new(provider.clone()));
        }
        crate::model::Model::for_host(&self.state_dir)
    }

    /// An origin as the site rules read it. Outside tests, itself.
    pub(super) fn origin_as(&self, origin: &str) -> String {
        #[cfg(test)]
        if let Some((_, origins)) = &self.test
            && let Some((_, stands_for)) = origins.iter().find(|(local, _)| local == origin)
        {
            return stands_for.clone();
        }
        origin.to_string()
    }

    /// The live session `id`, if there is one. A session whose runtime
    /// ended (its worker ends it once it sat idle too long) is forgotten.
    async fn get(&self, id: &str) -> Option<Arc<Entry>> {
        let mut sessions = self.sessions.lock().await;
        let entry = sessions.get(id)?.clone();
        if !entry.runtime.alive() {
            sessions.remove(id);
            if entry.runtime.ready["engine"] == terminal_browser::ENGINE {
                self.end(entry);
            } else {
                entry.free_profile();
                super::opened::forget(&self.state_dir, &entry.hash);
            }
            return None;
        }
        Some(entry)
    }

    /// Tests only: the session `id`, whoever opened it.
    #[cfg(all(test, any(target_os = "macos", feature = "linux-browser-tests")))]
    pub(super) async fn session_for_test(&self, id: &str) -> Arc<Entry> {
        self.get(id).await.expect("a live session")
    }

    /// The running session `id`, if `caller` opened it.
    pub(super) async fn session(&self, id: &str, caller: &str) -> Result<Arc<Entry>, Failure> {
        let Some(entry) = self.get(id).await else {
            return Err(self.not_live(id, caller));
        };
        if entry.owner != caller {
            return Err(not_owner());
        }
        entry.seen.lock().expect("seen lock").0 = Instant::now();
        Ok(entry)
    }

    /// Why `caller` has no live session `id`: a restart of the host ended
    /// it, or it was never one of theirs (or it closed, or idled out).
    fn not_live(&self, id: &str, caller: &str) -> Failure {
        match super::opened::ended(&self.state_dir, &hash_of(id)) {
            Some(owner) if owner == caller => session_ended(self.started),
            Some(_) => not_owner(),
            None => no_such_session(),
        }
    }

    /// How many sessions are open: what a host that stops ends.
    pub async fn open_sessions(&self) -> usize {
        let sessions = self.sessions.lock().await;
        sessions
            .values()
            .filter(|entry| entry.runtime.alive())
            .count()
    }

    /// A new session on `engine` (`cft` or `camoufox`) for `caller`, in a
    /// runtime of its own on the caller's profile for the engine, unless a
    /// session already runs on it. Answers the session's id, its only copy
    /// outside this map, and the session.
    pub(super) async fn open(
        &self,
        engine: &str,
        caller: Caller<'_>,
        task: Option<&str>,
    ) -> Result<(String, Arc<Entry>), Failure> {
        // A session that idled out leaves its profile now, not at the sweep.
        self.sweep().await;
        let (profile, lease) = match engine {
            // One app, the owner's: one session on it per host, so no two
            // sessions can take the same new window.
            "safari" => (None, Some(PathBuf::from(engine))),
            terminal_browser::ENGINE => (None, None),
            _ => {
                // Made only once the engine checks out (`start`).
                let profile = super::profile::of(&self.state_dir, &caller.principal(), engine)?;
                (Some(profile.clone()), Some(profile))
            }
        };
        let in_use = match lease {
            Some(profile)
                if !self
                    .in_use
                    .lock()
                    .expect("in use lock")
                    .insert(profile.clone()) =>
            {
                return Err(profile_in_use(engine));
            }
            lease => lease.map(|profile| InUse {
                set: self.in_use.clone(),
                profile,
            }),
        };
        let launching = Instant::now();
        let started = self.start(engine, profile.as_deref()).await;
        add_time(|phases| &mut phases.launch_ms, launching.elapsed());
        let runtime = Arc::new(started?);
        let session = Session::new(runtime.clone());
        let id = format!("s{}", letters(&rand::random::<[u8; 16]>()));
        if let Err(failure) = super::opened::record(&self.state_dir, &hash_of(&id), caller.key) {
            let _ = close_runtime(&runtime).await;
            return Err(failure);
        }
        let entry = Arc::new(Entry {
            session: Mutex::new(session),
            runtime,
            owner: caller.key.to_string(),
            safari_intent: if engine == "safari" {
                caller.agent_intent().map(str::to_owned)
            } else {
                None
            },
            hash: hash_of(&id),
            task: task.map(str::to_string),
            seen: std::sync::Mutex::new((Instant::now(), None)),
            serial: Mutex::new(None),
            calls: Default::default(),
            confirmations: Default::default(),
            handing: Default::default(),
            judged_sites: Default::default(),
            checkout: Default::default(),
            masks: Default::default(),
            profile: std::sync::Mutex::new(in_use),
        });
        self.sessions.lock().await.insert(id.clone(), entry.clone());
        Ok((id, entry))
    }

    async fn start(&self, engine: &str, profile: Option<&Path>) -> Result<Runtime, Failure> {
        let profile = if let Some(profile) = profile {
            // Check outside the worker's sandbox so it can reuse the receipt.
            let (state_dir, name) = (self.state_dir.clone(), engine.to_string());
            tokio::task::spawn_blocking(move || super::engine::verify(&state_dir, &name))
                .await
                .expect("the engine check does not panic")?;
            Some(super::profile::make(profile.to_path_buf())?)
        } else {
            None
        };
        #[cfg(test)]
        if let Some((latch, _)) = &self.test {
            return Runtime::start_with(
                latch,
                &self.state_dir,
                engine,
                profile.as_deref(),
                self.idle.unwrap_or(super::runtime::IDLE),
                self.headless,
            )
            .await;
        }
        Runtime::start(&self.state_dir, engine, profile.as_deref(), self.headless).await
    }

    /// Forgets the sessions whose runtime ended or that sat idle too long.
    pub async fn sweep(&self) {
        let ids: Vec<String> = self.sessions.lock().await.keys().cloned().collect();
        for id in ids {
            self.get(&id).await;
        }
    }

    /// Closes every runtime at once, for a host that is stopping. The
    /// records of those still live stay: the next host answers that a
    /// restart ended them.
    pub async fn close_all(&self) {
        for (_, entry) in self.sessions.lock().await.drain() {
            if entry.runtime.alive() {
                self.close_browser(entry);
            } else {
                self.end(entry);
            }
        }
        let closing = std::mem::take(&mut *self.closing.lock().expect("closing lock"));
        closing.join_all().await;
    }

    /// The sessions `caller` opened, without their ids: task label,
    /// engine, the site it was last on, its state and how long since its
    /// last call. No worker is asked.
    pub(super) async fn list(&self, caller: &str) -> Value {
        let ids: Vec<String> = self.sessions.lock().await.keys().cloned().collect();
        let mut listed = Vec::new();
        for id in ids {
            let Some(entry) = self.get(&id).await else {
                continue;
            };
            if entry.owner != caller {
                continue;
            }
            let (seen, site) = entry.seen.lock().expect("seen lock").clone();
            let state = if entry.runtime.filling.load(Ordering::SeqCst) {
                "paused"
            } else if entry.session.try_lock().is_err() {
                "busy"
            } else {
                "idle"
            };
            listed.push(json!({
                "task": entry.task,
                "engine": super::engine::named(entry.runtime.ready["engine"].as_str().unwrap_or_default()),
                "site": site,
                "state": state,
                "idle_s": seen.elapsed().as_secs(),
            }));
        }
        json!({"sessions": listed})
    }

    /// Ends session `id`, if `caller` opened it.
    pub(super) async fn close(&self, id: &str, caller: &str) -> Result<Value, Failure> {
        let entry = {
            let mut sessions = self.sessions.lock().await;
            let Some(entry) = sessions.get(id) else {
                return Err(self.not_live(id, caller));
            };
            if entry.owner != caller {
                return Err(not_owner());
            }
            sessions.remove(id).expect("found above")
        };
        self.close_session(entry).await
    }

    /// Ends the session whose id hashes to `hash`, whoever opened it: how
    /// an owner device ends a session it sees on the dashboard. None when
    /// no session has that hash.
    async fn close_by_hash(
        &self,
        hash: &str,
        audit: &mut Map<String, Value>,
    ) -> Option<Result<Value, Failure>> {
        let entry = {
            let mut sessions = self.sessions.lock().await;
            let id = sessions
                .iter()
                .find(|(_, entry)| entry.hash == hash)
                .map(|(id, _)| id.clone())?;
            sessions.remove(&id)?
        };
        entry.note(audit);
        audit.insert("by_owner_device".into(), json!(true));
        Some(self.close_session(entry).await)
    }

    /// Tests only: until every browser closing now has closed.
    #[cfg(test)]
    pub(super) async fn settled(&self) {
        let closing = std::mem::take(&mut *self.closing.lock().expect("closing lock"));
        closing.join_all().await;
    }

    /// A terminal-browser close reports whether its tab actually closed.
    /// Pinned engines keep their immediate response.
    async fn close_session(&self, entry: Arc<Entry>) -> Result<Value, Failure> {
        let attached = entry.runtime.ready["engine"] == terminal_browser::ENGINE;
        let closed = self.end(entry);
        if attached {
            closed.await.map_err(|_| {
                Failure::new(
                    code::engine_failed,
                    "terminal-browser tab cleanup stopped".into(),
                )
            })??;
        }
        Ok(json!({"closed": true}))
    }

    fn end(&self, entry: Arc<Entry>) -> oneshot::Receiver<Result<(), Failure>> {
        super::opened::forget(&self.state_dir, &entry.hash);
        self.close_browser(entry)
    }

    /// Close once every request underway has answered and release the
    /// profile. The host waits on these tasks when it stops.
    fn close_browser(&self, entry: Arc<Entry>) -> oneshot::Receiver<Result<(), Failure>> {
        let (done, closed) = oneshot::channel();
        let mut closing = self.closing.lock().expect("closing lock");
        while closing.try_join_next().is_some() {}
        closing.spawn(async move {
            let _all = entry.calls.write().await;
            let _turn = entry.session.lock().await;
            let result = close_runtime(&entry.runtime).await;
            entry.free_profile();
            let _ = done.send(result);
        });
        closed
    }
}

async fn close_runtime(runtime: &Runtime) -> Result<(), Failure> {
    if !matches!(
        tokio::time::timeout(CLOSING, runtime.close()).await,
        Ok(Ok(_))
    ) {
        runtime.stop().await;
    }
    runtime.release_tab().await
}

/// `browser`: one `latch browser` command, and the time it spent in each
/// phase (`add_time`), for its record.
pub async fn run(
    browsers: &Browsers,
    caller: &str,
    kind: &str,
    gate: Option<Gate<'_>>,
    args: Value,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> (Done, Timings) {
    timed(run_command(browsers, caller, kind, gate, args, send, recv)).await
}

/// What `work` gives, and the time it spent in each phase (`add_time`).
pub(super) async fn timed<T>(work: impl Future<Output = T>) -> (T, Timings) {
    PHASES
        .scope(Default::default(), async {
            let done = work.await;
            (done, PHASES.with(|phases| *phases.borrow()))
        })
        .await
}

async fn run_command(
    browsers: &Browsers,
    caller: &str,
    kind: &str,
    gate: Option<Gate<'_>>,
    args: Value,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Done {
    let command = args["command"].as_str().unwrap_or_default().to_string();
    // `open` names an engine (or none, for the host's default); every
    // other session command, a session id.
    let name = if command == "open" {
        args["engine"].as_str()
    } else {
        args["session"].as_str()
    }
    .unwrap_or_default()
    .to_string();
    let mut audit = Map::new();
    audit.insert("command".into(), json!(command));
    if !args["ppid"].is_null() {
        audit.insert("ppid".into(), args["ppid"].clone());
    }
    if command == "eval" {
        eval_audit(args["script"].as_str().unwrap_or_default(), &mut audit);
    }
    let mut input = None;
    if command == "upload" {
        match receive(&args, send, recv, &browsers.state_dir, &mut audit).await {
            Ok(file) => input = Some(file),
            Err(failure) => {
                return Done {
                    response: Response::error(&failure),
                    audit_args: Value::Object(audit),
                    outcome: failure.code,
                };
            }
        }
    }
    let caller = Caller {
        key: caller,
        device: kind == "device",
        gate,
    };
    let result = call(
        browsers,
        caller,
        &command,
        &name,
        &args,
        input.as_ref(),
        &mut audit,
    )
    .await;
    let (result, bytes) = match result {
        Ok(done) => done,
        Err(failure) => {
            if !failure.details["blocked_get"].is_null() {
                audit.insert("blocked_get".into(), failure.details["blocked_get"].clone());
            }
            return Done {
                response: Response::error(&failure),
                audit_args: Value::Object(audit),
                outcome: failure.code,
            };
        }
    };
    let Some(bytes) = bytes else {
        return Done {
            response: Response::Ok(result),
            audit_args: Value::Object(audit),
            outcome: "ok".into(),
        };
    };
    // A screenshot or a download: its details first, then its bytes.
    Done::send_bytes(send, result, &bytes, audit).await
}

/// A `fill`: its item, named by id or left to the page's site, is found
/// before it is judged; a suggestion taken by its id becomes the mapping
/// it stands for.
pub(super) async fn fill(
    browsers: &Browsers,
    entry: &Entry,
    caller: Caller<'_>,
    args: &Value,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    audit.insert("item".into(), args["item"].clone());
    let args = super::fill::named(browsers, entry, args).await?;
    audit.insert("item".into(), args["item"].clone());
    let args = super::fill::resolve(browsers, entry, &args).await?;
    let mut checking = None;
    if caller.gate.is_some() {
        let goal = entry.serial.lock().await.clone();
        let action = entry.fill_action(browsers, &args, goal.as_deref()).await?;
        let item = args["item"].as_str().unwrap_or_default();
        if let Some((record, covered)) = judged::Checkout::covering(browsers, entry, item, &action)
        {
            audit.insert("gate".into(), record);
            checking = Some(covered);
        } else {
            checking = judged::Checking::for_fill(item, &action);
            judged::judge(caller.gate, action, &entry.filled(), audit).await?;
        }
    }

    let filled = super::fill::run(browsers, entry, &args, checking.as_ref(), audit).await;
    judged::Checking::settle(checking, entry, filled.is_ok(), audit);
    filled
}

/// One command for `caller`, as `answer` runs it, the page in its answer
/// (or under its `page`) bounded to what the agent is shown (`shown`),
/// unless it asked for every element: `observe --all`, or `--scope`.
pub(super) async fn call(
    browsers: &Browsers,
    caller: Caller<'_>,
    command: &str,
    name: &str,
    args: &Value,
    input: Option<&std::fs::File>,
    audit: &mut Map<String, Value>,
) -> Result<(Value, Option<Vec<u8>>), Failure> {
    let mut answered = answer(browsers, caller, command, name, args, input, audit).await;
    if args["all"] != true && args["scope"].is_null() {
        match &mut answered {
            Ok((result, _)) => super::shown::bound(result),
            Err(failure) => super::shown::bound(&mut failure.details),
        }
    }
    answered
}

/// One command for `caller`: `open` on engine `name`, `sessions`, or a
/// command on session `name` (its id). An owner device may also `close`
/// any session by its hash.
async fn answer(
    browsers: &Browsers,
    caller: Caller<'_>,
    command: &str,
    name: &str,
    args: &Value,
    input: Option<&std::fs::File>,
    audit: &mut Map<String, Value>,
) -> Result<(Value, Option<Vec<u8>>), Failure> {
    let key = caller.key;
    match command {
        "sessions" => return Ok((browsers.list(key).await, None)),
        "open" => return open(browsers, caller, name, args, audit).await,
        "close" if caller.device => {
            if let Some(closed) = browsers.close_by_hash(name, audit).await {
                return closed.map(|closed| (closed, None));
            }
        }
        _ => {}
    }
    // The id a call names is recorded only as its hash, refused or not.
    audit.insert("session".into(), json!(hash_of(name)));
    // A request's history outlives its session and the host's restarts: it
    // is read by the session's id and the caller that sent it.
    if command == "do_history" {
        let request = args["request"].as_str().unwrap_or_default();
        audit.insert("request".into(), json!(request));
        return match args["shot"].as_str() {
            Some(shot) => {
                audit.insert("shot".into(), json!(shot));
                super::steps::shot(browsers, name, key, request, shot).map(|png| {
                    let meta = json!({"request": request, "shot": shot, "size": png.len()});
                    (meta, Some(png))
                })
            }
            None => {
                super::steps::history(browsers, name, key, request).map(|result| (result, None))
            }
        };
    }
    let entry = browsers.session(name, key).await?;
    entry.note(audit);
    // Under way until it answers, so a close waits for it; a handoff waits
    // on the owner, not the browser, and a close ends it.
    let _under_way = match command {
        "close" | "handoff" => None,
        _ => Some(entry.calls.read().await),
    };
    // While the owner has the session, only `close` reaches it.
    if entry.handing.load(Ordering::SeqCst) && command != "close" {
        return Err(super::handoff::handed_off());
    }
    // Not on the web: refused before the gatekeeper is asked.
    if matches!(command, "goto" | "tab")
        && let Some(url) = args["url"].as_str()
    {
        let settings = super::egress::host_settings(&browsers.state_dir)?;
        off_web(&settings, url, entry.runtime.ready["engine"].as_str()).await?;
    }
    // Later gate checks can fail after a click. Only mark checks before execution.
    let before_execution = |mut failure: Failure| {
        if command == "do" {
            failure.details["plan_started"] = json!(false);
        }
        failure
    };
    if command != "close" {
        let destination = match command {
            "goto" | "tab" => args["url"].as_str(),
            _ => None,
        };
        entry
            .check_safari(browsers, caller.gate, destination, audit)
            .await
            .map_err(before_execution)?;
    }
    // Bind the upload to the same reference even if another call changes
    // the most recent snapshot while the judge is deciding.
    let mut prepared;
    let args = match command {
        "do" => {
            prepared = super::fill::named_in_plan(browsers, &entry, args).await?;
            &prepared
        }
        "upload" if caller.gate.is_some() => {
            let pin = json!({"op":"pin","upload":true,"snapshot":args["snapshot"],"target":args["target"]});
            let (pinned, _) = match super::steps::call(&entry, pin, audit).await {
                Ok(reply) => reply,
                Err(failure) => {
                    entry
                        .check_read(browsers, caller.gate, &failure.details, audit)
                        .await?;
                    return Err(failure);
                }
            };
            if !pinned["snapshot"].is_string()
                || !pinned["origin"].is_string()
                || !pinned["page"].is_string()
            {
                return Err(Failure::new(code::stale_snapshot, "observe again".into()));
            }
            prepared = args.clone();
            prepared["snapshot"] = pinned["snapshot"].clone();
            prepared["destination"] = pinned["origin"].clone();
            prepared["page"] = pinned["page"].clone();
            &prepared
        }
        _ => args,
    };
    if let Some(gate) = caller.gate
        && let Some(action) = judged_action(browsers, &entry, command, args).await?
    {
        if let judged::Action::BrowserPlan { page, .. } = &action {
            entry
                .check_safari(browsers, Some(gate), Some(&page.url), audit)
                .await
                .map_err(before_execution)?;
        }
        judged::judge(Some(gate), action, &entry.filled(), audit)
            .await
            .map_err(before_execution)?;
    }
    let result = match command {
        "close" => browsers.close(name, key).await.map(|closed| (closed, None)),
        "fill" => fill(browsers, &entry, caller, args, audit)
            .await
            .map(|result| (result, None)),
        "do" => super::steps::run(browsers, &entry, name, key, caller.gate, args, audit)
            .await
            .map(|result| (result, None)),
        "handoff" => super::handoff::run(browsers, &entry, args, audit)
            .await
            .map(|result| (result, None)),
        "find" => super::steps::find(&entry, args, audit)
            .await
            .map(|result| (result, None)),
        "wait" => super::steps::wait(&entry, args, audit)
            .await
            .map(|result| (result, None)),
        _ => worker(browsers, &entry, caller.gate, command, args, input, audit).await,
    };
    if command != "close" && (result.is_ok() || !judged::safari_refused(audit)) {
        let answer = match &result {
            Ok((value, _)) => value,
            Err(failure) => &failure.details,
        };
        entry
            .check_read(browsers, caller.gate, answer, audit)
            .await
            .map_err(|failure| match (command, answer["trail"].as_array()) {
                ("do", Some(trail)) => super::steps::destination_error(failure, trail, audit),
                _ => failure,
            })?;
    }
    if result.is_ok() {
        last_site(&entry, audit);
    }
    result
}

/// What the gatekeeper judges of a session command before it runs, if
/// anything: a tab opened or a `goto` to a new destination, a plan,
/// and every `eval`, upload and download. A `fill` is judged
/// once its suggestion is resolved (`fill`).
async fn judged_action(
    browsers: &Browsers,
    entry: &Entry,
    command: &str,
    args: &Value,
) -> Result<Option<judged::Action>, Failure> {
    Ok(Some(match command {
        "tab" | "goto" if entry.runtime.ready["engine"] != "safari" => {
            let Some(url) = args["url"].as_str() else {
                return Ok(None);
            };
            let known = entry.judgment_key(url).is_some_and(|site| {
                entry
                    .judged_sites
                    .lock()
                    .expect("judged sites lock")
                    .contains(&site)
            });
            if known {
                return Ok(None);
            }
            judged::open_site(browsers, url)
        }
        "do" => {
            // A malformed plan is refused before anything runs: there is
            // nothing to judge.
            let plan = serde_json::from_value::<super::plan::Plan>(args["plan"].clone())
                .ok()
                .filter(|plan| plan.validate().is_ok());
            // Every step that can change something is judged, from `act`
            // or `do`; only moving around the page (scrolling, going back)
            // is free, like going to a site.
            let moves_only = |plan: &super::plan::Plan| {
                plan.steps.iter().all(|step| {
                    step.literal
                        .as_ref()
                        .is_some_and(|l| matches!(l.op, Op::Scroll | Op::Back))
                })
            };
            match plan {
                Some(mut plan) if !moves_only(&plan) => {
                    plan.resolve_facts();
                    let page = judged::page(browsers, entry).await?;
                    let names = judged::names(entry, &plan).await;
                    judged::plan(browsers, &plan, page, names)
                }
                _ => return Ok(None),
            }
        }
        "eval" => judged::Action::RunScript {
            site: judged::site(browsers, entry).await?,
            script: args["script"].as_str().unwrap_or_default().into(),
        },
        "upload" => judged::upload(browsers, args),
        "download_get" => {
            judged::download(
                browsers,
                entry,
                args["download"].as_str().unwrap_or_default(),
            )
            .await?
        }
        _ => return Ok(None),
    }))
}

/// Refuses an address the host's browser does not go to (another scheme,
/// or a local address the owner has not allowed `engine`, or any engine
/// when it is not known yet) before a session, an engine or the
/// gatekeeper is involved. The worker checks it again, for its own engine.
async fn off_web(settings: &Value, url: &str, engine: Option<&str>) -> Result<(), Failure> {
    let local = super::egress::local(settings, engine)?;
    let url = url.to_string();
    tokio::task::spawn_blocking(move || super::egress::requested(&url, local))
        .await
        .expect("the address check does not panic")
}

fn safari_access(settings: &Value, caller: Caller<'_>, auto: bool) -> Result<(), Failure> {
    if caller.device || settings["agent_safari"] == true {
        return Ok(());
    }
    if !auto
        && settings.get("agent_safari").is_none()
        && let Some(crate::gate::Caller::Agent { uid, .. }) = caller.gate.map(|gate| gate.caller)
        && super::egress::local(settings, Some("safari"))?
        && settings["prior_safari_agents"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == uid))
    {
        return Ok(());
    }
    Err(Failure::new(code::not_enabled, "This agent can’t use Safari. The owner can enable it for all trusted agents with latch browser setup --engine safari --agent-sign-ins on".into()))
}

/// Choose a browser before loading the first page. End the session if the page fails.
async fn open(
    browsers: &Browsers,
    caller: Caller<'_>,
    name: &str,
    args: &Value,
    audit: &mut Map<String, Value>,
) -> Result<(Value, Option<Vec<u8>>), Failure> {
    let auto = name == "auto";
    let needs = args["needs"].as_array().map_or(&[][..], Vec::as_slice);
    let valid = |n: &Value| crate::cli::BROWSER_NEEDS.iter().any(|v| n == v);
    if auto != args.get("needs").is_some() || auto && (needs.is_empty() || !needs.iter().all(valid))
    {
        return Err(Failure::new(
            code::bad_arguments,
            "auto requires valid browser needs".into(),
        ));
    }
    let url = args["url"].as_str();
    let settings = super::egress::host_settings(&browsers.state_dir)?;
    let granted = settings["agent_safari"] == true;
    let mut safari = auto
        && needs.iter().all(|n| n == "sign-in")
        && caller.agent_intent().is_some()
        && browsers.screen()
        && granted
        && super::egress::local(&settings, Some("safari"))?;
    let mut check = &mut *audit;
    let (engine, id, entry) = loop {
        let engine = if safari {
            Ok("safari")
        } else if auto || name.is_empty() {
            match super::engine::configured(&settings) {
                Ok(Some(engine)) if !auto || matches!(engine, "camoufox" | "cft") => Ok(engine),
                Err(err) => Err(err),
                _ => {
                    let dir = browsers.state_dir.clone();
                    tokio::task::spawn_blocking(move || super::engine::default(&dir))
                        .await
                        .expect("the engine check does not panic")
                }
            }
        } else {
            let Some(engine) = super::engine::unnamed(name) else {
                return Err(Failure::new(
                    code::bad_arguments,
                    format!(
                        "unknown engine {name:?}, use chrome, camoufox, safari or terminal-browser"
                    ),
                ));
            };
            Ok(engine)
        };
        if let Some(url) = url {
            off_web(&settings, url, engine.as_ref().ok().copied()).await?;
        }
        // Record the gate even when no default engine is installed.
        let _admission;
        if let Ok("safari") = engine {
            safari_access(&settings, caller, auto)?;
            let action = judged::safari(browsers, url, true);
            judged::judge(caller.gate, action, &[], check).await?;
            if !caller.device {
                let state = browsers.state_dir.clone();
                let (lock, current) = tokio::task::spawn_blocking(move || {
                    super::egress::locked_host_settings(&state)
                })
                .await
                .expect("reading settings does not panic")?;
                _admission = lock;
                safari_access(&current, caller, auto)?;
            }
        } else if let Some(url) = url {
            judged::judge(caller.gate, judged::open_site(browsers, url), &[], check).await?;
        }
        let engine = engine?;
        match browsers.open(engine, caller, args["task"].as_str()).await {
            Ok((id, entry)) => break (engine, id, entry),
            Err(e)
                if safari
                    && (e.code == code::screen_locked.name
                        || e.code == code::profile_in_use.name) =>
            {
                check = check
                    .entry("fallback")
                    .or_insert_with(|| json!({"reason":e.code}))
                    .as_object_mut()
                    .unwrap();
                safari = false
            }
            Err(e) => return Err(e),
        }
    };
    entry.note(audit);
    let loaded = worker(browsers, &entry, caller.gate, "open", args, None, audit).await;
    match loaded {
        Ok((mut result, bytes)) => {
            last_site(&entry, audit);
            if let Some(object) = result.as_object_mut() {
                object.insert("session".into(), json!(id));
                object.insert("engine".into(), json!(super::engine::named(engine)));
                if crate::sandbox::page_isolation_off() {
                    object.insert(
                        "page_isolation".into(),
                        json!(crate::sandbox::PAGE_ISOLATION_OFF),
                    );
                }
            }
            Ok((result, bytes))
        }
        Err(failure) => {
            let opened = browsers.sessions.lock().await.remove(&id);
            if let Some(entry) = opened {
                browsers.end(entry);
            }
            Err(failure)
        }
    }
}

/// Passes one call to the session's worker.
async fn worker(
    browsers: &Browsers,
    entry: &Entry,
    gate: Option<Gate<'_>>,
    command: &str,
    args: &Value,
    input: Option<&std::fs::File>,
    audit: &mut Map<String, Value>,
) -> Result<(Value, Option<Vec<u8>>), Failure> {
    let call = worker_call(command, args)?;
    if entry.runtime.filling.load(Ordering::SeqCst) {
        return Err(paused());
    }
    let mut session = entry.agent_session().await?;
    let reply = session
        .call_with(call, input)
        .await
        .map_err(|mut failure| {
            take_audit(&mut failure, audit);
            failure
        })?;
    if let Value::Object(worker) = reply.audit {
        audit.extend(worker);
    }
    if matches!(command, "open" | "goto" | "tab")
        && let Some(key) = args["url"].as_str().and_then(|url| entry.judgment_key(url))
    {
        entry
            .judged_sites
            .lock()
            .expect("judged sites lock")
            .insert(key);
    }
    let mut result = reply.result;
    if let Some(url) = result["url"].as_str() {
        entry.check_safari(browsers, gate, Some(url), audit).await?;
    }
    if command == "observe" {
        let inventory = session
            .call(json!({"op": "fill_inventory", "snapshot": result["snapshot"]}))
            .await?;
        result["fill"] = super::fill::offered(browsers, &inventory.result);
    }
    Ok((result, reply.bytes))
}

/// The page the call answered on: its site, for `sessions`.
fn last_site(entry: &Entry, audit: &Map<String, Value>) {
    if let Some(site) = audit
        .get("origin")
        .and_then(Value::as_str)
        .and_then(sites::site_of)
    {
        entry.seen.lock().expect("seen lock").1 = Some(site);
    }
}

/// A short hash of a session id: what the audit records.
pub(crate) fn hash_of(id: &str) -> String {
    letters(&Sha256::digest(id.as_bytes())[..6])
}

/// Bytes written as letters, `a` to `p` for each half byte. Session ids
/// and their hashes are letters only, so none can read as a code or card
/// digits in a grep of results and logs for a vault value.
fn letters(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .map(|nibble| char::from(b'a' + nibble))
        .collect()
}

/// The worker's call for a client command: the command's own arguments,
/// renamed into `core::Call`'s shape. Anything else in the request is
/// dropped here.
fn worker_call(command: &str, args: &Value) -> Result<Value, Failure> {
    let pick = |keys: &[&str]| {
        let mut call = Map::new();
        for key in keys {
            if !args[*key].is_null() {
                call.insert((*key).to_string(), args[*key].clone());
            }
        }
        call
    };
    let mut call = match command {
        // The active tab loads the URL, as `open` loads a new session's.
        "open" | "goto" => pick(&["url"]),
        "observe" => pick(&["tab", "scope"]),
        "text" | "screenshot" => Map::new(),
        "tab" => pick(&["action", "tab", "url"]),
        "dialog" => pick(&["accept", "text"]),
        "eval" => pick(&["script"]),
        "upload" => pick(&["snapshot", "target", "name", "size"]),
        "downloads" => Map::new(),
        "download_get" => pick(&["download"]),
        _ => {
            return Err(Failure::new(
                code::bad_command,
                format!("unknown browser command {command:?}"),
            ));
        }
    };
    let op = if command == "goto" { "open" } else { command };
    call.insert("op".into(), json!(op));
    Ok(Value::Object(call))
}

/// An `eval` script as the audit keeps it: verbatim up to 4 KiB, with its
/// full size and sha256, and the workarounds it reaches for.
fn eval_audit(script: &str, audit: &mut Map<String, Value>) {
    let (kept, cut) = tags::capped(script, MAX_SCRIPT_AUDIT);
    audit.insert("script".into(), json!(kept));
    if cut {
        audit.insert("script_truncated".into(), json!(true));
    }
    audit.insert("script_bytes".into(), json!(script.len()));
    audit.insert(
        "script_sha256".into(),
        json!(to_hex(&Sha256::digest(script.as_bytes()))),
    );
    audit.insert(
        "workaround_tags".into(),
        json!(tags::workaround_tags(script)),
    );
}

/// An upload's bytes from the client, after telling it to go ahead, in a
/// file under `dir` that is gone once dropped. The audit keeps the file's
/// name, size and sha256.
async fn receive(
    args: &Value,
    send: &mut (impl tokio::io::AsyncWrite + Unpin),
    recv: &mut (impl tokio::io::AsyncRead + Unpin),
    dir: &std::path::Path,
    audit: &mut Map<String, Value>,
) -> Result<std::fs::File, Failure> {
    let (Some(size), Some(name)) = (args["size"].as_u64(), args["name"].as_str()) else {
        return Err(Failure::new(
            code::bad_arguments,
            "an upload needs its size and name".into(),
        ));
    };
    audit.insert("file_name".into(), json!(name));
    audit.insert("file_size".into(), json!(size));
    if size > MAX_UPLOAD {
        return Err(Failure::new(
            code::file_too_large,
            format!("uploads are at most {MAX_UPLOAD} bytes"),
        ));
    }
    let go = serde_json::to_vec(&Response::Ok(json!({}))).expect("serializes");
    let lost = || Failure::new(code::connection_lost, "the upload broke off".into());
    wire::write_frame(send, &go).await.map_err(|_| lost())?;
    let spool = tempfile::tempfile_in(dir)
        .map_err(|err| Failure::new(code::upload_failed, err.to_string()))?;
    let mut spool = tokio::fs::File::from_std(spool);
    let sha256 = wire::copy(recv, &mut spool, size)
        .await
        .map_err(|_| lost())?;
    audit.insert("file_sha256".into(), json!(sha256));
    Ok(spool.into_std().await)
}

/// The worker's audit record of a failed call rides in the failure's
/// details; it goes to the audit, never to the agent.
pub(super) fn take_audit(failure: &mut Failure, audit: &mut Map<String, Value>) {
    if let Some(details) = failure.details.as_object_mut() {
        if let Some(Value::Object(worker)) = details.remove("audit") {
            audit.extend(worker);
        }
        if details.is_empty() {
            failure.details = Value::Null;
        }
    }
}

pub(super) fn paused() -> Failure {
    Failure::new(
        code::session_paused,
        "a vault fill holds this browser; nothing can be read or done until it finishes".into(),
    )
}

fn not_owner() -> Failure {
    Failure::new(
        code::not_owner,
        "that session was opened by another caller, and only that caller can use it; \
         open a session of your own with `latch browser open`"
            .into(),
    )
}

fn profile_in_use(engine: &str) -> Failure {
    if engine == "safari" {
        return Failure::new(
            code::profile_in_use,
            "a Safari session is already open on this host, which runs one at a time: wait for \
             it to close"
                .into(),
        );
    }
    let mut failure = Failure::new(
        code::profile_in_use,
        format!(
            "you already have a {} session open on this host, and your browser profile runs \
             one session at a time: open more tabs in it (`latch browser tab new URL`), or \
             `latch browser close` it first. `latch browser sessions` lists it; one whose id \
             is lost closes itself after 30 idle minutes",
            super::engine::named(engine)
        ),
    );
    failure.next = Some("latch browser tab new URL".into());
    failure
}

fn session_ended(started: jiff::Timestamp) -> Failure {
    let at = jiff::Timestamp::from_second(started.as_second()).unwrap_or(started);
    let mut failure = Failure::new(
        code::session_ended,
        format!(
            "this session ended when the host restarted at {at}: its tabs are gone, \
             and no retry brings it back; open a new session with `latch browser open URL` \
             and carry on from there"
        ),
    );
    failure.next = Some("latch browser open URL".into());
    failure.details = json!({"host_restarted_at": at.to_string()});
    failure
}

fn no_such_session() -> Failure {
    Failure::new(
        code::no_such_session,
        "you have no session with that id (it may have closed, or idled out); \
         `latch browser open` starts one and answers its id"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An upload past what fits in memory twice over is taken, its sha256
    /// that of every byte.
    #[tokio::test]
    async fn an_upload_past_a_hundred_megabytes_is_taken_whole() {
        use tokio::io::AsyncReadExt;
        let mib = 101;
        let size = mib << 20;
        let args = json!({"name": "big.bin", "size": size});
        let mut zeros = tokio::io::repeat(0).take(size);
        let (mut audit, mut sink, dir) = (Map::new(), tokio::io::sink(), tempfile::tempdir());
        let file = receive(
            &args,
            &mut sink,
            &mut zeros,
            dir.unwrap().path(),
            &mut audit,
        )
        .await
        .unwrap();
        assert_eq!(file.metadata().unwrap().len(), size);
        let mut hasher = Sha256::new();
        for _ in 0..mib {
            hasher.update([0u8; 1 << 20]);
        }
        assert_eq!(audit["file_size"], size);
        assert_eq!(audit["file_sha256"], to_hex(&hasher.finalize()));
    }

    #[test]
    fn a_worker_call_carries_only_its_commands_arguments() {
        let args = json!({
            "command": "upload", "session": "default", "ppid": 7,
            "target": "e3", "snapshot": "o2", "name": "a.csv", "size": 3, "url": "ignored"
        });
        assert_eq!(
            worker_call("upload", &args).unwrap(),
            json!({"op": "upload", "target": "e3", "snapshot": "o2", "name": "a.csv", "size": 3})
        );
        assert_eq!(worker_call("text", &args).unwrap(), json!({"op": "text"}));
        assert_eq!(
            worker_call("goto", &args).unwrap(),
            json!({"op": "open", "url": "ignored"}),
            "the active tab loads it, as a new session's does"
        );
        assert_eq!(worker_call("hover", &args).unwrap_err().code, "bad_command");
    }

    #[test]
    fn an_eval_script_is_audited_verbatim_up_to_4_kib_with_its_tags() {
        let script = "window.fetch = (...a) => spy(...a); 1";
        let mut audit = Map::new();
        eval_audit(script, &mut audit);
        assert_eq!(audit["script"], script);
        assert!(audit.get("script_truncated").is_none());
        assert_eq!(audit["workaround_tags"], json!(["patches_network"]));
        assert_eq!(audit["script_bytes"], script.len());

        let long = format!("{}// end", "x;".repeat(3000));
        let mut audit = Map::new();
        eval_audit(&long, &mut audit);
        assert_eq!(audit["script"].as_str().unwrap().len(), MAX_SCRIPT_AUDIT);
        assert_eq!(audit["script_truncated"], true);
        assert_eq!(audit["script_bytes"], long.len());
        assert_eq!(
            audit["script_sha256"],
            to_hex(&Sha256::digest(long.as_bytes()))
        );
    }

    #[test]
    fn a_failed_calls_audit_goes_to_the_record_not_the_agent() {
        let mut failure = Failure::new(code::stale_snapshot, "observe again".into());
        failure.details =
            json!({"audit": {"target": "e1", "origin": "https://a.example"}, "snapshot": "o4"});
        let mut audit = Map::new();
        take_audit(&mut failure, &mut audit);
        assert_eq!(
            Value::Object(audit),
            json!({"target": "e1", "origin": "https://a.example"})
        );
        assert_eq!(failure.details, json!({"snapshot": "o4"}));
        let mut bare = Failure::new(code::timeout, "slow".into());
        bare.details = json!({"audit": {}});
        take_audit(&mut bare, &mut Map::new());
        assert!(bare.details.is_null());
    }
}
