//! The shared core: one browser session's agent commands, written once for
//! every engine on top of the driver contract (`driver.rs`).
//!
//! It owns snapshots and refs. A snapshot (`o3`) is one reading of the
//! active tab by latch's page reader (`reader.js`), every frame included;
//! a ref (`e7`) is one element in it, bound to its frame's document. A ref
//! whose document was replaced, or whose element is gone, is refused with
//! `stale_snapshot` and never guessed again.
//!
//! Each answer carries the result for the agent and, separately, what the
//! host's audit may record: never page text, field values or typed text.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::driver::{Driver, Event, Frame, Tab};

mod fill;
mod look;
use crate::failure::{Failure, code};
pub use look::{Condition, fingerprint, strings};

/// The most elements one snapshot lists, across all frames.
pub const MAX_ELEMENTS: usize = 200;
/// Snapshots kept per session; refs in older ones are stale. A plan's
/// steps may each name a ref from a page latch returned earlier, so this
/// keeps several.
const KEEP: usize = 16;
/// Page text: `observe`'s preview and `text`'s whole answer.
const PREVIEW_CHARS: usize = 1500;
const TEXT_CHARS: usize = 20_000;
/// The largest JSON result an `eval` may return.
const MAX_EVAL_RESULT: usize = 1024 * 1024;
/// How far one `scroll` moves, in CSS pixels.
const SCROLL: f64 = 600.0;
/// How long one call may take, every wait for the engine in it together;
/// typing adds time per character, and a wait its own.
pub const CALL: Duration = Duration::from_secs(60);
const PER_CHARACTER: Duration = Duration::from_millis(200);
/// The most frames one snapshot reads; the rest are left out (`truncated`).
pub const MAX_FRAMES: usize = 50;

/// One call from the host, as the worker reads it.
#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Call {
    Open {
        url: Option<String>,
    },
    Observe {
        tab: Option<String>,
        scope: Option<String>,
    },
    Text,
    Screenshot,
    /// A screenshot for a plan's trail.
    Shot,
    Act {
        snapshot: Option<String>,
        action: Action,
        target: Option<String>,
        text: Option<String>,
        /// A step of a plan: the answer carries no element list, and the
        /// latest snapshot shown the agent stays what it was.
        #[serde(default)]
        quiet: bool,
        /// What the host judged: the action is made only if what it acts
        /// on, and the lines around it, still hash to this.
        #[serde(default)]
        guard: Option<Guard>,
    },
    /// The elements with `role`, read afresh, and those whose accessible
    /// name is exactly `name`: `find`. The agent sees only the candidates.
    Resolve {
        role: String,
        name: String,
    },
    /// The snapshot a ref is read in (`snapshot`, else the latest shown),
    /// checked to hold it: how a plan pins its refs before it runs.
    Pin {
        #[serde(default)]
        upload: bool,
        snapshot: Option<String>,
        target: String,
    },
    /// Each target's role and name as its snapshot (`snapshot`, else the
    /// latest shown) listed them, read from nothing on the page now: what
    /// the judge is shown beside a plan step's ref. `null` for one it
    /// doesn't hold.
    Named {
        targets: Vec<Named>,
    },
    /// What a click (or, with `enter`, an Enter in a field) would act on,
    /// and the lines around it: what the host judges the action's
    /// consequence on, and binds a confirmation to.
    Review {
        snapshot: Option<String>,
        target: String,
        #[serde(default)]
        enter: bool,
        /// With the fields it submits, for a judged confirmation.
        #[serde(default)]
        fields: bool,
    },
    /// The page now: where it is, its first lines and an element list.
    Glance,
    /// Where the active tab is: its URL and title, nothing read from it.
    Page,
    /// The page's lines and its non-secret field values, for a judgement.
    Lines,
    /// The page as one pass of an instruction step sees it; with `step`,
    /// which lines on screen were written since that step began (`begin`
    /// starts it here).
    View {
        #[serde(default)]
        step: Option<String>,
        #[serde(default)]
        begin: bool,
    },
    /// Waits up to `within_ms` for `condition`.
    Wait {
        condition: Condition,
        within_ms: u64,
    },
    Tab {
        action: TabAction,
        tab: Option<String>,
        url: Option<String>,
    },
    Dialog {
        accept: bool,
        text: Option<String>,
    },
    Tabs,
    /// A handoff begins: the session's window to the front for the owner.
    Front,
    /// A handoff has ended: every ref from before it is refused.
    Forget,
    /// The agent's script; the host audits it.
    Eval {
        script: String,
    },
    /// `size` bytes of the file follow the call's line.
    Upload {
        snapshot: Option<String>,
        target: String,
        name: String,
        size: u64,
    },
    Downloads,
    DownloadGet {
        download: String,
    },
    /// Every element of a snapshot as a fill sees it; pauses nothing.
    FillInventory {
        #[serde(default)]
        snapshot: Option<String>,
    },
    /// The steps of a vault fill, which the host runs in order (`fill.rs`).
    PrepareFill(fill::Prepare),
    SetValue {
        target: String,
        value: String,
        /// The value this one is a piece of, split across boxes.
        #[serde(default)]
        whole: Option<String>,
        /// A secret (a password, a code, a card or identity secret): no GET
        /// request may carry it while it may be on the page.
        #[serde(default)]
        secret: bool,
        /// A value sites format as they like (a card's number or expiry): the field
        /// keeps it whatever separators either side puts in it.
        #[serde(default)]
        formatted: bool,
    },
    FillSubmit {
        target: String,
    },
    /// After a login's identifier stage: its next stage, read privately.
    NextStage,
    FillCleanup,
    FillResume {
        /// After a login's submit: the answer says what the page shows
        /// (`shows`).
        #[serde(default)]
        shows: bool,
    },
    /// Keeps the session open, touching no browser: what a handoff sends
    /// while the owner takes longer than the session may sit idle.
    Ping,
    /// Closes the browser, ending the session.
    Close,
}

impl Call {
    /// How long this call may take, from its line to its answer, when a
    /// call with nothing to type or wait for has `base` (`CALL`).
    pub fn limit(&self, base: Duration) -> Duration {
        match self {
            Call::Act {
                text: Some(text), ..
            } => base + PER_CHARACTER * text.chars().count() as u32,
            Call::Wait { within_ms, .. } => base + Duration::from_millis(*within_ms),
            _ => base,
        }
    }

    /// The address this call loads, when it names one.
    pub fn loads(&self) -> Option<&str> {
        match self {
            Call::Open { url: Some(url) }
            | Call::Tab {
                action: TabAction::New,
                url: Some(url),
                ..
            } => Some(url),
            _ => None,
        }
    }
}

/// The reviewed context an action was judged on (`Call::Review`, with
/// `enter`), as its [`fingerprint`].
#[derive(Deserialize, Serialize, Debug)]
pub struct Guard {
    pub fingerprint: String,
    #[serde(default)]
    pub enter: bool,
    /// For a confirmation: bound to the values its form submits, not the
    /// lines around it (`look::fingerprint`).
    pub form: bool,
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Click,
    Type,
    Select,
    Press,
    Scroll,
    Back,
}

#[derive(Deserialize, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum TabAction {
    New,
    Switch,
    Close,
}

struct Ref {
    frame: Frame,
    index: usize,
    /// Its ref's number: `e7` is 7.
    number: usize,
    /// Its role and accessible name, as the reading listed them: text the
    /// page wrote.
    role: String,
    name: String,
    /// The origin of the page it was read in.
    origin: String,
}

struct Snapshot {
    id: String,
    tab: String,
    refs: Vec<Ref>,
}

/// A ref in the snapshot it is read in (else the latest shown), for
/// `Call::Named`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Named {
    #[serde(default)]
    pub snapshot: Option<String>,
    pub target: String,
}

/// A fresh reading of the active tab, as the agent sees it.
struct Reading {
    snapshot: String,
    elements: Vec<Value>,
    frames: Vec<Value>,
    truncated: bool,
}

impl Reading {
    fn into_json(self, into: &mut Map<String, Value>) {
        into.insert("snapshot".into(), json!(self.snapshot));
        into.insert("elements".into(), json!(self.elements));
        if self.frames.len() > 1 {
            into.insert("frames".into(), json!(self.frames));
        }
        if self.truncated {
            into.insert("truncated".into(), json!(true));
        }
    }
}

/// A call's answer: what the agent gets, and what the audit records.
pub struct Answer {
    pub result: Value,
    pub audit: Value,
    /// A screenshot's bytes, sent after the answer line.
    pub bytes: Option<Vec<u8>>,
}

pub struct Core<D: Driver> {
    pub driver: D,
    snapshots: VecDeque<Snapshot>,
    next_snapshot: u32,
    /// Bytes the current call sends after its answer: a screenshot, a download.
    bytes: Option<Vec<u8>>,
    uploads: u32,
    /// The agent is shut out: a fill is under way, or its cleanup could not
    /// be confirmed.
    paused: bool,
    fill: fill::State,
    /// The current call's readings are latch's own, not shown the agent.
    quiet: bool,
    /// The latest snapshot shown the agent: what a ref without
    /// `--snapshot` is read in.
    last_shown: Option<String>,
    /// Each element's ref number, by its tab, and its frame, document and
    /// identity there: an element keeps its ref from one reading to the
    /// next, and a new one gets the next number, never one another element
    /// had.
    numbers: HashMap<String, HashMap<(String, String, u64), usize>>,
    next_number: usize,
    /// When the current call's reading stops starting frames.
    read_until: Option<Instant>,
    /// How long the current call has waited for pages to settle (and a
    /// `wait` for its condition), if it has: its audit's `settle_ms`.
    settled: Option<Duration>,
}

/// Where a ref's element is, ready for input.
struct Located {
    x: f64,
    y: f64,
    kind: String,
    options: Vec<String>,
}

impl<D: Driver> Core<D> {
    pub fn new(driver: D) -> Self {
        Core {
            driver,
            snapshots: VecDeque::new(),
            next_snapshot: 0,
            bytes: None,
            uploads: 0,
            paused: false,
            fill: fill::State::default(),
            quiet: false,
            last_shown: None,
            numbers: HashMap::new(),
            next_number: 0,
            read_until: None,
            settled: None,
        }
    }

    /// The driver's `settle`, its time counted in the call's `settle_ms`.
    /// A new tab off the web is told of with no address, as `tabs` lists it.
    fn settle(&mut self) -> Result<Vec<Event>, Failure> {
        let settling = Instant::now();
        let events = self.driver.settle();
        self.settled = Some(self.settled.unwrap_or_default() + settling.elapsed());
        let mut events = events?;
        for event in &mut events {
            if let Event::NewTab { url, .. } = event
                && !super::egress::shown(url)
            {
                url.clear();
            }
        }
        Ok(events)
    }

    /// Bounds the call about to run (`Driver::limit`). A reading stops
    /// starting frames with a quarter of the call's time left, for the
    /// rest of the call.
    pub fn limit(&mut self, deadline: Instant) {
        let left = deadline.saturating_duration_since(Instant::now());
        self.read_until = Some(deadline - left / 4);
        self.driver.limit(Some(deadline));
    }

    /// Runs one call. Close is the worker's to do, not the core's.
    /// The audit record goes with an error too, as its details' `audit`,
    /// which the host takes out before the agent sees the error.
    /// `input` is an upload's bytes, in a file in the upload folder, or why
    /// they couldn't be written there.
    pub fn call(
        &mut self,
        call: Call,
        input: Option<std::io::Result<tempfile::NamedTempFile>>,
    ) -> Result<Answer, Failure> {
        let mut audit = Map::new();
        self.settled = None;
        let fill_step = matches!(
            call,
            Call::PrepareFill(_)
                | Call::SetValue { .. }
                | Call::FillSubmit { .. }
                | Call::NextStage
                | Call::FillCleanup
                | Call::FillResume { .. }
                | Call::Tabs
        );
        if self.paused && !fill_step {
            let mut failure = Failure::new(
                code::session_paused,
                "a vault fill holds this session; nothing can be read or done until it finishes"
                    .into(),
            );
            failure.details = json!({"audit": {}});
            return Err(failure);
        }
        self.quiet = matches!(
            call,
            Call::Act { quiet: true, .. }
                | Call::Resolve { .. }
                | Call::Lines
                | Call::View { .. }
                | Call::Shot
                | Call::Wait { .. }
                | Call::Pin { upload: false, .. }
                | Call::Named { .. }
                | Call::Review { .. }
                | Call::FillInventory { .. }
        );
        let result = match call {
            Call::Resolve { role, name } => self.resolve(&role, &name, &mut audit),
            Call::Pin {
                snapshot,
                target,
                upload,
            } => self.pin(snapshot.as_deref(), &target, upload),
            Call::Named { targets } => Ok(self.named(&targets)),
            Call::Review {
                snapshot,
                target,
                enter,
                fields,
            } => self.review(snapshot.as_deref(), &target, enter, fields, &mut audit),
            Call::Glance => self.glance(&mut audit),
            Call::Page => self.page(&mut audit).map(Value::Object),
            Call::Lines => self.lines(&mut audit),
            Call::View { step, begin } => self.view(step.as_deref(), begin, &mut audit),
            Call::Wait {
                condition,
                within_ms,
            } => {
                let waiting = Instant::now();
                let waited = self.wait(condition, within_ms, &mut audit);
                // All of it is waiting, its own settling included.
                self.settled = Some(waiting.elapsed());
                waited
            }
            Call::FillInventory { snapshot } => self.fill_inventory(snapshot.as_deref()),
            Call::PrepareFill(prepare) => self.prepare_fill(prepare, &mut audit),
            Call::NextStage => self.next_stage(),
            Call::SetValue {
                target,
                value,
                whole,
                secret,
                formatted,
            } => self.set_value(&target, &value, whole.as_deref(), secret, formatted),
            Call::FillSubmit { target } => self.fill_submit(&target),
            Call::FillCleanup => self.fill_cleanup(),
            Call::FillResume { shows } => self.fill_resume(shows, &mut audit),
            Call::Open { url } => self.open(url.as_deref(), &mut audit),
            Call::Observe { tab, scope } => {
                self.observe(tab.as_deref(), scope.as_deref(), &mut audit)
            }
            Call::Text => self.text(&mut audit),
            Call::Screenshot | Call::Shot => self.screenshot(&mut audit),
            Call::Act {
                snapshot,
                action,
                target,
                text,
                quiet: _,
                guard,
            } => self.act(
                snapshot.as_deref(),
                action,
                target.as_deref(),
                text.as_deref(),
                guard.as_ref(),
                &mut audit,
            ),
            Call::Tab { action, tab, url } => {
                self.tab(action, tab.as_deref(), url.as_deref(), &mut audit)
            }
            Call::Dialog { accept, text } => self.dialog(accept, text.as_deref(), &mut audit),
            Call::Tabs => self.tabs().map(|tabs| json!({"tabs": tabs})),
            Call::Front => self.driver.front().map(|()| json!({"front": true})),
            Call::Forget => {
                self.snapshots.clear();
                self.last_shown = None;
                Ok(json!({"forgot": true}))
            }
            Call::Eval { script } => self.eval(&script, &mut audit),
            Call::Upload {
                snapshot,
                target,
                name,
                size,
            } => self.upload(
                snapshot.as_deref(),
                &target,
                &name,
                input.expect("an upload's bytes come with it"),
                size,
                &mut audit,
            ),
            Call::Downloads => self.downloads(&mut audit),
            Call::DownloadGet { download } => self.download_get(&download, &mut audit),
            Call::Close => unreachable!("the worker closes the browser"),
            Call::Ping => unreachable!("the worker answers a ping"),
        };
        self.lift_guard();
        if let Some(settled) = self.settled {
            audit.insert("settle_ms".into(), json!(settled.as_millis() as u64));
        }
        match result {
            Ok(result) => Ok(Answer {
                bytes: self.bytes.take(),
                result,
                audit: Value::Object(audit),
            }),
            Err(mut failure) => {
                let mut details = failure.details.as_object().cloned().unwrap_or_default();
                details.insert("audit".into(), Value::Object(audit));
                failure.details = Value::Object(details);
                Err(failure)
            }
        }
    }

    /// The browser, for what the worker does between calls.
    pub fn browser(&mut self) -> &mut D {
        &mut self.driver
    }

    /// A fresh reading for an error's details, when the page can be read.
    pub fn reading_for(&mut self, failure: &mut Failure) {
        // During a fill the page may hold a vault value: no reading goes out.
        // A step of a plan gets its reading from the host, once the plan ends.
        if self.paused
            || self.quiet
            || !matches!(
                failure.code.as_str(),
                "stale_snapshot" | "covered_target" | "no_such_target"
            )
            || self.driver.dialog_open()
        {
            return;
        }
        if let Ok(reading) = self.read(None) {
            let mut details = failure.details.as_object().cloned().unwrap_or_default();
            reading.into_json(&mut details);
            failure.details = Value::Object(details);
        }
    }

    fn open(
        &mut self,
        url: Option<&str>,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        if let Some(url) = url {
            self.no_dialog()?;
            self.driver.navigate(url)?;
        }
        let mut result = self.page(audit)?;
        let reading = self.read(None)?;
        reading.into_json(&mut result);
        Ok(Value::Object(result))
    }

    fn observe(
        &mut self,
        tab: Option<&str>,
        scope: Option<&str>,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        if let Some(tab) = tab {
            self.driver.switch_tab(tab)?;
        }
        self.no_dialog()?;
        let scope = match scope {
            Some(target) => Some(self.bound(None, target)?),
            None => None,
        };
        let mut result = self.page(audit)?;
        let reading = self.read(scope)?;
        reading.into_json(&mut result);
        let main = self.main_frame()?;
        let text = self
            .driver
            .run(&main, &format!("__latch.text({PREVIEW_CHARS})"))?;
        result.insert("text".into(), text["text"].clone());
        result.insert("tabs".into(), json!(self.tabs()?));
        let events = self.settle()?;
        if !events.is_empty() {
            result.insert("events".into(), json!(events));
        }
        Ok(Value::Object(result))
    }

    /// Refuses, before anything is dispatched, a command whose optional
    /// feature this engine lacks. The audit records which one.
    fn needs(&mut self, capability: &str, audit: &mut Map<String, Value>) -> Result<(), Failure> {
        if self
            .driver
            .capabilities()
            .iter()
            .any(|have| have == capability)
        {
            return Ok(());
        }
        audit.insert("capability".into(), json!(capability));
        let mut failure = Failure::new(
            code::unsupported_capability,
            format!("this session's engine has no {capability}"),
        );
        failure.details = json!({"capability": capability});
        Err(failure)
    }

    fn eval(&mut self, script: &str, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        self.page(audit)?;
        self.needs("eval", audit)?;
        self.no_dialog()?;
        self.no_value_on_page("eval")?;
        let value = self.driver.eval(script)?;
        let size = serde_json::to_vec(&value).map_or(0, |bytes| bytes.len());
        if size > MAX_EVAL_RESULT {
            return Err(Failure::new(
                code::output_too_large,
                format!("the script's result is {size} bytes; the limit is {MAX_EVAL_RESULT}"),
            ));
        }
        let events = self.settle()?;
        let mut result = Map::new();
        result.insert("value".into(), value);
        if !events.is_empty() {
            result.insert("events".into(), json!(events));
        }
        Ok(Value::Object(result))
    }

    fn upload(
        &mut self,
        snapshot: Option<&str>,
        target: &str,
        name: &str,
        file: std::io::Result<tempfile::NamedTempFile>,
        size: u64,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        audit.insert("target".into(), json!(target));
        let before = self.page(audit)?;
        self.needs("upload", audit)?;
        self.no_dialog()?;
        let (snapshot, position) = self.bound(snapshot, target)?;
        audit.insert("snapshot".into(), json!(snapshot));
        let (frame, index) = self.reference(&snapshot, position)?;
        let is_file = self.driver.run(
            &frame,
            &format!("__latch.isFileInput({snapshot:?}, {index})"),
        )?;
        if is_file.is_null() {
            return Err(stale());
        }
        if is_file != true {
            return Err(Failure::new(
                code::wrong_target,
                "upload needs a file input".into(),
            ));
        }
        // Each upload in its own folder, under the name the client gave.
        let name = Path::new(name)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| Failure::new(code::bad_arguments, "the file needs a name".into()))?
            .to_string();
        self.uploads += 1;
        let folder = self.driver.upload_folder().join(self.uploads.to_string());
        fs::create_dir_all(&folder)
            .and_then(|()| file?.persist(folder.join(&name)).map_err(|err| err.error))
            .map_err(|err| Failure::new(code::upload_failed, err.to_string()))?;
        // Check the effective origin in the same evaluation that obtains
        // the element handle. A replaced frame must never get the file.
        let origin = &self.snapshot(&snapshot)?.refs[position].origin;
        let expected = if origin == "opaque" { "null" } else { origin };
        self.driver.set_files(
            &frame,
            &format!(
                "self.origin === {} ? __latch.elementAt({snapshot:?}, {index}) : null",
                json!(expected)
            ),
            &[folder.join(&name)],
        )?;
        let events = self.settle()?;
        let mut result = Map::new();
        result.insert("action".into(), json!("upload"));
        result.insert("target".into(), json!({"ref": target}));
        result.insert("file".into(), json!({"name": name, "size": size}));
        result.insert("dispatched".into(), json!(true));
        self.after(&before, events, &mut result)?;
        Ok(Value::Object(result))
    }

    fn downloads(&mut self, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        self.page(audit)?;
        self.needs("downloads", audit)?;
        Ok(json!({"downloads": self.driver.downloads()?}))
    }

    /// A completed download's bytes, sent after the answer.
    fn download_get(&mut self, id: &str, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        self.page(audit)?;
        self.needs("downloads", audit)?;
        audit.insert("download".into(), json!(id));
        let (download, path) = self.driver.download_file(id)?;
        audit.insert("download_origin".into(), json!(audited(&download.url)));
        let bytes =
            fs::read(&path).map_err(|err| Failure::new(code::download_failed, err.to_string()))?;
        let result =
            json!({"download": download.download, "name": download.name, "size": bytes.len()});
        self.bytes = Some(bytes);
        Ok(result)
    }

    fn text(&mut self, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        self.no_dialog()?;
        let mut result = self.page(audit)?;
        let main = self.main_frame()?;
        let text = self
            .driver
            .run(&main, &format!("__latch.text({TEXT_CHARS})"))?;
        result.insert("text".into(), text["text"].clone());
        if text["truncated"] == true {
            result.insert("truncated".into(), json!(true));
        }
        Ok(Value::Object(result))
    }

    /// The fields holding a value latch filled show blank in the picture.
    fn screenshot(&mut self, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        self.no_dialog()?;
        self.page(audit)?;
        let (meta, png) = self.blanked(|driver| driver.screenshot())?;
        self.bytes = Some(png);
        Ok(meta)
    }

    fn act(
        &mut self,
        snapshot: Option<&str>,
        action: Action,
        target: Option<&str>,
        text: Option<&str>,
        guard: Option<&Guard>,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        audit.insert("action".into(), json!(action));
        self.no_dialog()?;
        let before = self.page(audit)?;
        let mut result = Map::new();
        result.insert("action".into(), json!(action));
        result.insert(
            "page".into(),
            json!({"url": before["url"], "title": before["title"]}),
        );
        let mut clicked = None;
        match (action, target) {
            (Action::Back, _) => {
                if !self.driver.back()? {
                    return Err(Failure::new(
                        code::no_history,
                        "this tab has nothing to go back to".into(),
                    ));
                }
            }
            (Action::Scroll, None | Some("page")) => {
                let main = self.main_frame()?;
                let size = self.driver.run(&main, "[innerWidth, innerHeight]")?;
                let (x, y) = (
                    size[0].as_f64().unwrap_or(0.0) / 2.0,
                    size[1].as_f64().unwrap_or(0.0) / 2.0,
                );
                self.driver.wheel(x, y, scroll_delta(text)?)?;
                result.insert("target".into(), json!("page"));
            }
            (_, Some(target)) => {
                audit.insert("target".into(), json!(target));
                if let Some(snapshot) = snapshot {
                    audit.insert("snapshot".into(), json!(snapshot));
                }
                let (snapshot, position) = self.bound(snapshot, target)?;
                let element = self.element(&snapshot, position)?;
                audit.insert("snapshot".into(), json!(snapshot));
                audit.insert("role".into(), element["role"].clone());
                result.insert(
                    "target".into(),
                    json!({"ref": target, "role": element["role"], "name": element["name"], "row": element["row"]}),
                );
                if let Some(guard) = guard {
                    let now = self.review(
                        Some(&snapshot),
                        target,
                        guard.enter,
                        guard.form,
                        &mut Map::new(),
                    )?;
                    if fingerprint(&now, guard.form) != guard.fingerprint {
                        return Err(Failure::new(
                            code::context_changed,
                            "what this action acts on, its fields or the lines around it, changed after latch judged it; nothing was sent".into(),
                        ));
                    }
                }
                if matches!(action, Action::Click | Action::Press) {
                    let (frame, _) = self.reference(&snapshot, position)?;
                    let shown = self.driver.run(&frame, "__latch.seen()").ok();
                    clicked = shown.map(|shown| (frame, shown));
                }
                self.dispatch(action, &snapshot, position, text)?;
            }
            _ => {
                return Err(Failure::new(
                    code::bad_target,
                    "act takes a ref (eN) from a page latch returned".into(),
                ));
            }
        }
        result.insert("dispatched".into(), json!(true));
        audit.insert("dispatched".into(), json!(true));
        let events = self.settle()?;
        self.no_secret_sent()?;
        // A dialog the click opened blocks the page's scripts: it is the
        // answer, and nothing can be compared or read until it is gone.
        if self.driver.dialog_open() {
            clicked = None;
        }
        if let Some((frame, shown)) = &clicked {
            let page = self.page(&mut Map::new())?;
            let same = ["tab", "url", "title"]
                .iter()
                .all(|key| page.get(*key) == before.get(*key));
            if same && self.driver.run(frame, "__latch.seen()").ok().as_ref() == Some(shown) {
                result.insert("unchanged".into(), json!(true));
                audit.insert("unchanged".into(), json!(true));
            }
        }
        if clicked.is_some()
            && let Some(marks) = self.marks()
        {
            result.insert("marks".into(), marks.clone());
            audit.insert("marks".into(), marks);
        }
        self.after(&before, events, &mut result)?;
        Ok(Value::Object(result))
    }

    /// What the page itself marks after a click, across its frames: none
    /// when no frame that could be read marks anything, which says nothing
    /// about the page's forms.
    fn marks(&mut self) -> Option<Value> {
        let mut marks: Map<String, Value> = Map::new();
        for frame in self.driver.frames().ok()? {
            if self.read_until.is_some_and(|end| Instant::now() >= end) {
                break;
            }
            let Ok(found) = self.driver.run(&frame, "__latch.marks()") else {
                continue;
            };
            for key in ["required_empty", "invalid", "errors"] {
                for mark in found[key].as_array().into_iter().flatten() {
                    let list = marks.entry(key).or_insert_with(|| json!([]));
                    let list = list.as_array_mut().expect("a list");
                    if !list.contains(mark) {
                        list.push(mark.clone());
                    }
                }
            }
        }
        (!marks.is_empty()).then_some(Value::Object(marks))
    }

    /// What changed, the page's first lines, events, and a fresh element
    /// list, unless a dialog now blocks the page.
    fn after(
        &mut self,
        before: &Map<String, Value>,
        events: Vec<Event>,
        result: &mut Map<String, Value>,
    ) -> Result<(), Failure> {
        if !events.is_empty() {
            result.insert("events".into(), json!(events));
        }
        if self.driver.dialog_open() {
            result.insert("blocked_by_dialog".into(), json!(true));
            return Ok(());
        }
        let mut now = Map::new();
        let page = self.page(&mut now)?;
        let mut changed = Map::new();
        for key in ["tab", "url", "title"] {
            if page.get(key) != before.get(key) {
                changed.insert(key.into(), page[key].clone());
            }
        }
        if !changed.is_empty() {
            result.insert("changed".into(), Value::Object(changed));
        }
        if self.quiet {
            return Ok(());
        }
        result.insert("lines".into(), json!(self.first_lines(5)?));
        self.read(None)?.into_json(result);
        Ok(())
    }

    fn prepare_input(&mut self, frame: &Frame, keys: bool) -> Result<bool, Failure> {
        let paced = self.driver.pace_input(keys)?;
        if paced {
            self.check_document(frame)?;
        }
        Ok(paced)
    }

    /// One input on the element at `position` in `snapshot`.
    fn dispatch(
        &mut self,
        action: Action,
        snapshot: &str,
        position: usize,
        text: Option<&str>,
    ) -> Result<(), Failure> {
        let (frame, index) = self.reference(snapshot, position)?;
        match action {
            Action::Click => {
                let at = self.locate(snapshot, position)?;
                self.prepare_input(&frame, false)?;
                self.driver.click(at.x, at.y)
            }
            Action::Type => {
                let text = required(text, "type needs the text to type")?;
                let at = self.locate(snapshot, position)?;
                if at.kind != "text" {
                    return Err(Failure::new(
                        code::wrong_target,
                        "type needs a text field".into(),
                    ));
                }
                self.prepare_input(&frame, false)?;
                self.driver.click(at.x, at.y)?;
                // A dialog's focus lock left active under a dialog stacked on
                // it puts the focus straight back where it was, and keys would
                // go there: the value goes in as a page's own script sets one,
                // with its input and change events.
                if !self.takes_focus(&frame, snapshot, index, true)? {
                    return self.set_text(&frame, snapshot, position, text, None);
                }
                // Read the value after focus handlers run and verify the target in the same call.
                let typed = format!("__latch.typedInto({snapshot:?}, {index})");
                let before = self.driver.run(&frame, &typed)?;
                if before.is_null() {
                    return Err(stale());
                }
                if before["focused"] != true {
                    return Err(Failure::new(
                        code::not_focused,
                        "focus moved away from the target; no key was sent".into(),
                    ));
                }
                // Keys go only where the engine can verify its page holds the
                // focus; where it can't (Safari behind another window or
                // app), the value goes in the same way, unless it carries a
                // line break: a set value would drop the Enter it presses.
                match self
                    .driver
                    .select_all()
                    .and_then(|()| self.driver.type_text(text))
                {
                    Err(failure)
                        if failure.code == "not_focused" && !text.contains(['\n', '\r']) =>
                    {
                        return self.set_text(&frame, snapshot, position, text, Some(failure));
                    }
                    keys => keys?,
                }
                // A dialog the keys opened, or a page they replaced (an
                // Enter that sent the form), shows they were taken.
                if self.driver.dialog_open() {
                    return Ok(());
                }
                let after = match self.driver.run(&frame, &typed) {
                    Err(failure) if failure.code == "stale_snapshot" => return Ok(()),
                    after => after?,
                };
                // Keys the page moved on elsewhere were taken too.
                if after["focused"] == true
                    && after["value"] == before["value"]
                    && after["value"] != json!(text)
                {
                    return Err(Failure::new(
                        code::type_failed,
                        "the typing left the field as it was: the page did not take the keys"
                            .into(),
                    ));
                }
                Ok(())
            }
            Action::Select => {
                let choice = required(text, "select needs the option to choose")?;
                let at = self.locate(snapshot, position)?;
                if at.kind != "select" {
                    return Err(Failure::new(
                        code::wrong_target,
                        "select needs a drop-down (select)".into(),
                    ));
                }
                if !at.options.iter().any(|option| option == choice) {
                    let mut failure = Failure::new(
                        code::no_such_target,
                        format!("no option {choice:?} in that list"),
                    );
                    failure.details = json!({"options": at.options});
                    return Err(failure);
                }
                // Focused, the list takes the option's label typed as keys,
                // as a person picks one without opening it.
                self.focus(&frame, snapshot, index)?;
                self.driver.type_text(choice)?;
                let selected = self
                    .driver
                    .run(&frame, &format!("__latch.selected({snapshot:?}, {index})"))?;
                if selected != json!([choice]) {
                    return Err(Failure::new(
                        code::select_failed,
                        format!("typing {choice:?} chose {selected}; pick it another way"),
                    ));
                }
                Ok(())
            }
            Action::Press => {
                let key = required(text, "press needs a key, such as Enter")?;
                self.focus(&frame, snapshot, index)?;
                self.driver.press(key)
            }
            Action::Scroll => {
                let at = self.locate(snapshot, position)?;
                self.driver.wheel(at.x, at.y, scroll_delta(text)?)
            }
            Action::Back => unreachable!("handled without a target"),
        }
    }

    /// Gives the element the focus, so keys go to it; refused when it does
    /// not take it (hidden, disabled, or not focusable).
    fn focus(&mut self, frame: &Frame, snapshot: &str, index: usize) -> Result<(), Failure> {
        if !self.takes_focus(frame, snapshot, index, false)? {
            return Err(Failure::new(
                code::not_focused,
                "that element did not take the focus (hidden, disabled, not focusable, or a dialog keeps the focus to itself); no key was sent"
                    .into(),
            ));
        }
        Ok(())
    }

    /// The field's value set as a page's own script sets one, with its input
    /// and change events.
    fn set_text(
        &mut self,
        frame: &Frame,
        snapshot: &str,
        position: usize,
        text: &str,
        keys_refused: Option<Failure>,
    ) -> Result<(), Failure> {
        let (_, index) = self.reference(snapshot, position)?;
        let origin = self.snapshot(snapshot)?.refs[position].origin.clone();
        // Checked in the same evaluation, so a page that replaced the one
        // read never gets the text. The reader names a sandboxed frame's
        // origin opaque, where its location says "null"; a srcdoc frame's
        // location names no origin.
        let expected = if origin == "opaque" { "null" } else { &origin };
        let refused_keys = keys_refused.is_some();
        let guarded = |value: &Value| {
            format!(
                "location.origin === {} || location.href === 'about:srcdoc' ? \
                 __latch.setText({snapshot:?}, {index}, {value}, {}) : null",
                json!(expected),
                refused_keys
            )
        };
        // Where the engine refused the keys, the field is asked first, with no
        // value, whether it is a secret, which never goes to the page's script.
        if let Some(refused) = keys_refused {
            match self.driver.run(frame, &guarded(&Value::Null))? {
                Value::Null => return Err(stale()),
                held if held["secret"] == true => return Err(refused),
                _ => {}
            }
        }
        let held = self.driver.run(frame, &guarded(&json!(text)))?;
        if held.is_null() {
            return Err(stale());
        }
        if held != json!(text) {
            return Err(Failure::new(
                code::type_failed,
                "the field did not retain the requested value".into(),
            ));
        }
        Ok(())
    }

    /// Whether the element has the focus, given it if it has not.
    fn takes_focus(
        &mut self,
        frame: &Frame,
        snapshot: &str,
        index: usize,
        typing: bool,
    ) -> Result<bool, Failure> {
        // Pacing and raising a background window can both move focus.
        let paced = self.prepare_input(frame, true)?;
        let mut focused = self
            .driver
            .run(frame, &format!("__latch.focus({snapshot:?}, {index})"))?;
        // A focus handler can navigate or queue a move to another control.
        if paced {
            self.check_document(frame)?;
            if !typing && focused == true {
                focused = self
                    .driver
                    .run(frame, &format!("__latch.hasFocus({snapshot:?}, {index})"))?;
            }
        }
        if focused.is_null() {
            return Err(stale());
        }
        Ok(focused == true)
    }

    /// Brings the element into view and finds a point that reaches it,
    /// twice, so a target still moving is refused. A page can move under
    /// the scroll that brought it into view (a header that sticks once the
    /// page scrolls), so after a scroll the first point is the one found
    /// once the page has moved.
    fn locate(&mut self, snapshot: &str, position: usize) -> Result<Located, Failure> {
        self.locate_with(snapshot, position, false)
    }

    /// `locate`, with the element centred by the first read when `centre`.
    fn locate_with(
        &mut self,
        snapshot: &str,
        position: usize,
        centre: bool,
    ) -> Result<Located, Failure> {
        let (frame, index) = self.reference(snapshot, position)?;
        let read = |centre: bool| format!("__latch.locate({snapshot:?}, {index}, {centre})");
        let pause = || std::thread::sleep(std::time::Duration::from_millis(80));
        let mut first = self.driver.run(&frame, &read(centre))?;
        if first["scrolled"] == true {
            pause();
            first = self.driver.run(&frame, &read(false))?;
        }
        pause();
        let second = self.driver.run(&frame, &read(false))?;
        let refused = |reason: &str| {
            let mut failure = Failure::new(
                code::covered_target,
                format!("that element is {reason}; observe again"),
            );
            failure.details = json!({"reason": reason});
            failure
        };
        let covered_by = |cover: &Value| {
            let mut failure = Failure::new(
                code::covered_target,
                format!(
                    "that element is covered by {}; observe again",
                    covering(cover)
                ),
            );
            failure.details = json!({"reason": "covered", "covered_by": cover});
            failure
        };
        if second["gone"] == true {
            return Err(stale());
        }
        if second["hidden"] == true {
            return Err(refused("hidden"));
        }
        if second["disabled"] == true {
            return Err(refused("disabled"));
        }
        if second["covered"] == true {
            return Err(match second.get("cover") {
                Some(cover) => covered_by(cover),
                None => refused("covered"),
            });
        }
        let moved = ["x", "y"].iter().any(|axis| {
            (first[axis].as_f64().unwrap_or(0.0) - second[axis].as_f64().unwrap_or(0.0)).abs() > 2.0
        });
        if moved {
            return Err(refused("moving"));
        }
        let (dx, dy) = self.driver.frame_offset(&frame)?;
        let (x, y) = (
            second["x"].as_f64().unwrap_or(0.0) + dx,
            second["y"].as_f64().unwrap_or(0.0) + dy,
        );
        // Not covered in its own document is not enough for an element in
        // a frame: the pages around the frame may draw over it. The frame
        // cannot see them, so the nearest scroll may have left it under
        // them: it is centred once, as a covered target is.
        if !self.driver.reaches(&frame, x, y)? {
            if !centre {
                return self.locate_with(snapshot, position, true);
            }
            let mut failure = refused("covered");
            failure.message =
                "that element is covered by the page around its frame; observe again".into();
            return Err(failure);
        }
        Ok(Located {
            x,
            y,
            kind: second["kind"].as_str().unwrap_or_default().to_string(),
            options: second["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o.as_str().map(str::to_string))
                .collect(),
        })
    }

    fn tab(
        &mut self,
        action: TabAction,
        tab: Option<&str>,
        url: Option<&str>,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        audit.insert("action".into(), json!(format!("{action:?}").to_lowercase()));
        let need_tab = || required(tab, "name the tab, such as t2");
        match action {
            TabAction::New => {
                self.driver.new_tab(url)?;
            }
            TabAction::Switch => self.driver.switch_tab(need_tab()?)?,
            TabAction::Close => {
                let active = self.driver.active_tab();
                self.driver.close_tab(tab.unwrap_or(&active))?;
            }
        }
        let mut result = self.page(audit)?;
        result.insert("tabs".into(), json!(self.tabs()?));
        if !self.driver.dialog_open() {
            self.read(None)?.into_json(&mut result);
        }
        Ok(Value::Object(result))
    }

    fn dialog(
        &mut self,
        accept: bool,
        text: Option<&str>,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        audit.insert(
            "action".into(),
            json!(if accept { "accept" } else { "dismiss" }),
        );
        self.driver.answer_dialog(accept, text)?;
        let events = self.settle()?;
        let before = Map::new();
        let mut result = Map::new();
        result.insert(
            "answered".into(),
            json!(if accept { "accept" } else { "dismiss" }),
        );
        self.after(&before, events, &mut result)?;
        let page = self.page(audit)?;
        result.extend(page);
        Ok(Value::Object(result))
    }

    /// The session's tabs as an agent sees them: one off the web is listed
    /// with no address and no title, which can repeat the address.
    fn tabs(&mut self) -> Result<Vec<Tab>, Failure> {
        let mut tabs = self.driver.tabs()?;
        for tab in &mut tabs {
            if !super::egress::shown(&tab.url) {
                tab.url.clear();
                tab.title.clear();
            }
        }
        Ok(tabs)
    }

    /// The active tab's id, URL and title, and the audit's origin and path.
    fn page(&mut self, audit: &mut Map<String, Value>) -> Result<Map<String, Value>, Failure> {
        let tabs = self.driver.tabs()?;
        let active = tabs
            .iter()
            .find(|tab| tab.active)
            .cloned()
            .ok_or_else(|| Failure::new(code::browser_gone, "the session has no tab".into()))?;
        audit.insert("tab".into(), json!(active.tab));
        audit.insert("origin".into(), json!(audited(&active.url)));
        if !super::egress::shown(&active.url) {
            let failure = super::egress::not_shown(&active.url);
            self.driver.navigate("about:blank")?;
            return Err(failure);
        }
        let mut page = Map::new();
        page.insert("tab".into(), json!(active.tab));
        page.insert("url".into(), json!(active.url));
        page.insert("title".into(), json!(active.title));
        Ok(page)
    }

    fn main_frame(&mut self) -> Result<Frame, Failure> {
        self.driver
            .frames()?
            .into_iter()
            .next()
            .ok_or_else(|| Failure::new(code::browser_gone, "the tab has no frame".into()))
    }

    /// `expression`'s answer in `frame`, or `None` when the frame went away
    /// since: pages drop frames all the time, and one being replaced holds
    /// nothing yet.
    fn in_frame(&mut self, frame: &Frame, expression: &str) -> Result<Option<Value>, Failure> {
        match self.driver.run(frame, expression) {
            Ok(found) => Ok(Some(found)),
            Err(failure) if failure.code == "stale_snapshot" => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    /// Reads the active tab into a new snapshot: every frame, or only the
    /// element `scope` and what is inside it.
    fn read(&mut self, scope: Option<(String, usize)>) -> Result<Reading, Failure> {
        self.next_snapshot += 1;
        let id = format!("o{}", self.next_snapshot);
        let frames = self.driver.frames()?;
        let tab = self.driver.active_tab();
        let scoped = match &scope {
            Some((snapshot, position)) => {
                let (frame, index) = self.reference(snapshot, *position)?;
                Some((snapshot.clone(), index, frame.id))
            }
            None => None,
        };
        let mut refs = Vec::new();
        let mut elements = Vec::new();
        let mut listed = Vec::new();
        // A scoped reading reads one frame, wherever it is in the tree.
        let read_at_most = if scoped.is_some() {
            frames.len()
        } else {
            MAX_FRAMES
        };
        let mut truncated = frames.len() > read_at_most;
        let mut out_of_time = None;
        for (n, frame) in frames.iter().take(read_at_most).enumerate() {
            let label = format!("f{n}");
            let parent = frame
                .parent
                .as_ref()
                .and_then(|parent| frames.iter().position(|f| &f.id == parent))
                .map(|at| format!("f{at}"));
            let left = MAX_ELEMENTS - refs.len();
            let expression = match &scoped {
                Some((snapshot, index, scope_frame)) => {
                    if &frame.id != scope_frame {
                        continue;
                    }
                    format!("__latch.read({id:?}, {left}, {snapshot:?}, {index})")
                }
                None => format!("__latch.read({id:?}, {left}, null, 0)"),
            };
            if self.read_until.is_some_and(|end| Instant::now() >= end) {
                truncated = true;
                out_of_time.get_or_insert_with(|| {
                    Failure::new(code::timeout, "the page did not answer in time".into())
                });
                break;
            }
            let read = match self.driver.run(frame, &expression) {
                Ok(read) => read,
                // A frame that did not answer in time is left out, and said so.
                Err(failure) if failure.code == "timeout" => {
                    truncated = true;
                    out_of_time = Some(failure);
                    continue;
                }
                // A frame that went away while being read is left out.
                Err(_) => continue,
            };
            if read["stale"] == true {
                return Err(stale());
            }
            let mut entry = json!({"frame": label, "origin": read["origin"], "url": read["url"]});
            if let Some(parent) = parent {
                entry["parent"] = json!(parent);
            }
            listed.push(entry);
            for (index, element) in read["elements"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let identity = read["ids"][index].as_u64().ok_or_else(|| {
                    Failure::new(
                        code::engine_error,
                        "the page's reader listed an element with no identity".into(),
                    )
                })?;
                let key = (frame.id.clone(), frame.document.clone(), identity);
                let next = &mut self.next_number;
                let number = *self
                    .numbers
                    .entry(tab.clone())
                    .or_default()
                    .entry(key)
                    .or_insert_with(|| {
                        *next += 1;
                        *next
                    });
                let mut element = element.clone();
                element["ref"] = json!(format!("e{number}"));
                if n > 0 {
                    element["frame"] = json!(label);
                }
                refs.push(Ref {
                    frame: frame.clone(),
                    index,
                    number,
                    role: element["role"].as_str().unwrap_or_default().to_string(),
                    name: element["name"].as_str().unwrap_or_default().to_string(),
                    origin: read["origin"].as_str().unwrap_or_default().to_string(),
                });
                elements.push(element);
            }
            if read["more"] == true || refs.len() >= MAX_ELEMENTS {
                truncated = true;
            }
        }
        if listed.is_empty()
            && let Some(failure) = out_of_time
        {
            return Err(failure);
        }
        // A document gone from the tab takes its elements' numbers with it.
        if let Some(known) = self.numbers.get_mut(&tab) {
            known.retain(|(frame, document, _), _| {
                frames
                    .iter()
                    .any(|f| &f.id == frame && &f.document == document)
            });
        }
        self.snapshots.push_back(Snapshot {
            id: id.clone(),
            tab,
            refs,
        });
        if !self.quiet {
            self.last_shown = Some(id.clone());
        }
        while self.snapshots.len() > KEEP {
            self.snapshots.pop_front();
        }
        Ok(Reading {
            snapshot: id,
            elements,
            frames: listed,
            truncated,
        })
    }

    fn snapshot(&self, id: &str) -> Result<&Snapshot, Failure> {
        self.snapshots.iter().find(|s| s.id == id).ok_or_else(stale)
    }

    /// The frame and in-frame index of the element at `position` in `snapshot`.
    fn reference(&self, snapshot: &str, position: usize) -> Result<(Frame, usize), Failure> {
        let entry = self
            .snapshot(snapshot)?
            .refs
            .get(position)
            .ok_or_else(stale)?;
        Ok((entry.frame.clone(), entry.index))
    }

    fn resolve_ref(
        &self,
        snapshot: Option<&str>,
        target: &str,
    ) -> Result<(&Snapshot, usize), Failure> {
        let number = target
            .strip_prefix('e')
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                Failure::new(
                    code::bad_target,
                    format!("{target:?} is not a ref; refs look like e7"),
                )
            })?;
        let id = snapshot.or(self.last_shown.as_deref()).ok_or_else(stale)?;
        let snapshot = self.snapshot(id)?;
        let Some(position) = snapshot.refs.iter().position(|r| r.number == number) else {
            return Err(Failure::new(
                code::no_such_target,
                format!("snapshot {} has no {target}", snapshot.id),
            ));
        };
        Ok((snapshot, position))
    }

    /// The snapshot and position `target` names, checked against the page as
    /// it is now: same tab, same frame document.
    fn bound(&mut self, snapshot: Option<&str>, target: &str) -> Result<(String, usize), Failure> {
        let (snapshot, position) = self.resolve_ref(snapshot, target)?;
        let entry = &snapshot.refs[position];
        if snapshot.tab != self.driver.active_tab() {
            return Err(stale());
        }
        let (id, frame) = (snapshot.id.clone(), entry.frame.clone());
        self.check_document(&frame)?;
        Ok((id, position))
    }

    fn check_document(&mut self, frame: &Frame) -> Result<(), Failure> {
        let now = self.driver.frames()?;
        if !now
            .iter()
            .any(|f| f.id == frame.id && f.document == frame.document)
        {
            return Err(stale());
        }
        Ok(())
    }

    /// The element as `snapshot` listed it, looked up again by the reader.
    fn element(&mut self, snapshot: &str, position: usize) -> Result<Value, Failure> {
        let (frame, index) = self.reference(snapshot, position)?;
        let read = self.driver.run(
            &frame,
            &format!("__latch.describeAt({snapshot:?}, {index})"),
        )?;
        if read.is_null() {
            return Err(stale());
        }
        Ok(read)
    }

    fn no_dialog(&self) -> Result<(), Failure> {
        if self.driver.dialog_open() {
            return Err(Failure::new(
                code::dialog_open,
                "a dialog is open; answer it with `dialog accept|dismiss`".into(),
            ));
        }
        Ok(())
    }
}

fn required<'a>(text: Option<&'a str>, message: &str) -> Result<&'a str, Failure> {
    text.ok_or_else(|| Failure::new(code::bad_arguments, message.to_string()))
}

fn scroll_delta(text: Option<&str>) -> Result<f64, Failure> {
    match text {
        None | Some("down") => Ok(SCROLL),
        Some("up") => Ok(-SCROLL),
        Some(other) => Err(Failure::new(
            code::bad_arguments,
            format!("scroll goes up or down, not {other:?}"),
        )),
    }
}

/// A URL as the audit names it: an http(s) one by scheme, host and port,
/// any other by its scheme; never its userinfo, path, query or fragment.
pub fn audited(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => {
            parsed.origin().ascii_serialization()
        }
        Ok(parsed) => format!("{}:", parsed.scheme()),
        Err(_) => "unparseable".into(),
    }
}

/// A URL's origin and path, never its query or fragment.
pub fn origin_and_path(url: &str) -> (String, String) {
    let without = url.split(['?', '#']).next().unwrap_or_default();
    match without.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = match rest.find('/') {
                Some(at) => (&rest[..at], &rest[at..]),
                None => (rest, "/"),
            };
            (format!("{scheme}://{host}"), path.to_string())
        }
        // about:blank, data: and the like have no origin to name.
        None => (
            without.split(':').next().unwrap_or_default().to_string() + ":",
            String::new(),
        ),
    }
}

/// What the page's reader says covers an element, in words: a frame by
/// its site, anything else by its role and name.
pub fn covering(cover: &Value) -> String {
    let (role, name) = (
        cover["role"].as_str().unwrap_or("generic"),
        cover["name"].as_str().unwrap_or_default(),
    );
    match cover["frame"].as_str() {
        Some("opaque") => "a frame".into(),
        Some(site) => format!("a frame from {site}"),
        None if name.is_empty() => format!("a {role} element"),
        None => format!("{role} {name:?}"),
    }
}

/// A frame's document, as a confirmation is bound to it.
fn document_key(frame: &Frame) -> String {
    format!("{}/{}", frame.id, frame.document)
}

fn stale() -> Failure {
    Failure::new(
        code::stale_snapshot,
        "that ref is from a page that has changed; observe again".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure::Exit;

    #[test]
    fn the_audit_keeps_origin_and_path_but_never_the_query() {
        assert_eq!(
            origin_and_path("https://shop.example/cart/1?token=abc#top"),
            ("https://shop.example".into(), "/cart/1".into())
        );
        assert_eq!(
            origin_and_path("http://127.0.0.1:5000"),
            ("http://127.0.0.1:5000".into(), "/".into())
        );
        assert_eq!(
            origin_and_path("data:text/html,<p>secret</p>"),
            ("data:".into(), "".into())
        );
        assert_eq!(origin_and_path("about:blank"), ("about:".into(), "".into()));
    }

    #[test]
    fn calls_parse_from_the_hosts_lines() {
        let call: Call = serde_json::from_value(json!({
            "op": "act", "action": "click", "target": "e3", "snapshot": "o2"
        }))
        .unwrap();
        assert!(matches!(
            call,
            Call::Act {
                action: Action::Click,
                ..
            }
        ));
        assert!(
            serde_json::from_value::<Call>(json!({"op": "review", "target": "e3", "enter": true}))
                .is_ok()
        );
        assert!(serde_json::from_value::<Call>(json!({"op": "act", "action": "hover"})).is_err());
        assert_eq!(scroll_delta(Some("up")).unwrap(), -SCROLL);
        assert!(scroll_delta(Some("left")).is_err());
    }

    /// An engine with no optional features: only enough of the contract
    /// to say where it is, and to go somewhere else; with `typed`, a page
    /// whose one text field the engine can't verify holds the focus, as
    /// Safari behind another window, and the value last set in it.
    #[derive(Default)]
    struct Bare {
        url: String,
        typed: Option<Value>,
        documents: std::collections::VecDeque<String>,
        clicked: bool,
        focused: bool,
        redirect: bool,
        replaced: bool,
        rejects_keys: bool,
        secret: bool,
        events: Vec<Event>,
    }

    impl Driver for Bare {
        fn limit(&mut self, _: Option<Instant>) {}
        fn tabs(&mut self) -> Result<Vec<super::super::driver::Tab>, Failure> {
            Ok(vec![super::super::driver::Tab {
                tab: "t1".into(),
                url: self.url.clone(),
                title: "Cart".into(),
                opener: None,
                active: true,
            }])
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn dialog_open(&self) -> bool {
            false
        }
        fn active_tab(&self) -> String {
            "t1".into()
        }
        fn new_tab(&mut self, _: Option<&str>) -> Result<String, Failure> {
            unreachable!()
        }
        fn front(&mut self) -> Result<(), Failure> {
            unreachable!()
        }
        fn switch_tab(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn close_tab(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn navigate(&mut self, url: &str) -> Result<(), Failure> {
            self.url = url.to_string();
            Ok(())
        }
        fn back(&mut self) -> Result<bool, Failure> {
            self.url = "blob:https://shop.example/receipt".into();
            Ok(true)
        }
        fn frames(&mut self) -> Result<Vec<Frame>, Failure> {
            Ok(vec![Frame {
                id: "F0".into(),
                parent: None,
                document: self.documents.pop_front().unwrap(),
            }])
        }
        fn run(&mut self, _: &Frame, script: &str) -> Result<Value, Failure> {
            assert!(self.typed.is_some());
            let script = match script.split_once(" ? ") {
                // The page shown is always https://shop.example.
                Some((check, _))
                    if !check.starts_with(r#"location.origin === "https://shop.example""#) =>
                {
                    return Ok(Value::Null);
                }
                Some((_, call)) => call,
                None => script,
            };
            let (call, args) = script.split_once('(').unwrap();
            Ok(match call {
                "__latch.locate" => json!({"x": 10, "y": 10, "kind": "text"}),
                "__latch.focus" => {
                    self.focused = !self.redirect;
                    json!(true)
                }
                "__latch.hasFocus" => json!(self.focused),
                "__latch.typedInto" if self.replaced => Value::Null,
                "__latch.typedInto" => {
                    json!({"focused": self.focused, "value": if self.focused { "0" } else { "" }})
                }
                "__latch.setText" => {
                    let args: Vec<Value> = serde_json::from_str(&format!(
                        "[{}]",
                        args.strip_suffix(") : null").unwrap()
                    ))
                    .unwrap();
                    if args[3] == true && self.secret {
                        return Ok(json!({"secret": true}));
                    }
                    if args[2].is_null() {
                        return Ok(json!({}));
                    }
                    let value = args[2].clone();
                    self.typed = Some(value.clone());
                    value
                }
                _ => unreachable!("{script}"),
            })
        }
        fn call(&mut self, _: &Frame, _: &str, _: Vec<Value>) -> Result<Value, Failure> {
            unreachable!()
        }
        fn holds_focus(&mut self, _: &Frame) -> Result<bool, Failure> {
            Ok(true)
        }
        fn reaches(&mut self, _: &Frame, _: f64, _: f64) -> Result<bool, Failure> {
            Ok(self.typed.is_some())
        }
        fn frame_offset(&mut self, _: &Frame) -> Result<(f64, f64), Failure> {
            Ok((0.0, 0.0))
        }
        fn pace_input(&mut self, _: bool) -> Result<bool, Failure> {
            self.focused = false;
            Ok(!self.documents.is_empty())
        }
        fn click(&mut self, _: f64, _: f64) -> Result<(), Failure> {
            assert!(self.typed.is_some());
            self.clicked = true;
            Ok(())
        }
        fn type_text(&mut self, _: &str) -> Result<(), Failure> {
            assert!(self.rejects_keys);
            Ok(())
        }
        fn select_all(&mut self) -> Result<(), Failure> {
            assert!(self.typed.is_some());
            if self.rejects_keys {
                return Ok(());
            }
            Err(Failure::new(code::not_focused, "not focused".into()))
        }
        fn press(&mut self, _: &str) -> Result<(), Failure> {
            assert!(self.focused, "focus was lost during the input delay");
            Ok(())
        }
        fn wheel(&mut self, _: f64, _: f64, _: f64) -> Result<(), Failure> {
            unreachable!()
        }
        fn settle(&mut self) -> Result<Vec<Event>, Failure> {
            Ok(std::mem::take(&mut self.events))
        }
        fn answer_dialog(&mut self, _: bool, _: Option<&str>) -> Result<(), Failure> {
            unreachable!()
        }
        fn eval(&mut self, _: &str) -> Result<Value, Failure> {
            unreachable!()
        }
        fn set_files(
            &mut self,
            _: &Frame,
            _: &str,
            _: &[std::path::PathBuf],
        ) -> Result<(), Failure> {
            unreachable!()
        }
        fn upload_folder(&self) -> std::path::PathBuf {
            unreachable!()
        }
        fn downloads(&mut self) -> Result<Vec<super::super::driver::Download>, Failure> {
            unreachable!()
        }
        fn download_file(
            &mut self,
            _: &str,
        ) -> Result<(super::super::driver::Download, std::path::PathBuf), Failure> {
            unreachable!()
        }
        fn screenshot(&mut self) -> Result<(Value, Vec<u8>), Failure> {
            unreachable!()
        }
        fn close(&mut self) -> Value {
            unreachable!()
        }
    }

    #[test]
    fn a_tab_a_page_took_off_the_web_is_never_read() {
        // Reading it would panic: the refusal comes first, and leaves it blank.
        let mut core = Core::new(Bare::default());
        for (call, url, scheme) in [
            (
                Call::Text,
                "file:///Users/someone/latch/state/config.json",
                "file:",
            ),
            (Call::Screenshot, "data:text/html,hi", "data:"),
            (
                Call::Eval { script: "1".into() },
                "chrome://version/",
                "chrome:",
            ),
        ] {
            core.driver.url = url.into();
            let failure = core.call(call, None).err().unwrap();
            assert_eq!(
                (failure.exit, failure.code.as_str()),
                (Exit::Denied, "url_refused")
            );
            assert!(failure.message.contains(scheme), "{}", failure.message);
            assert_eq!(core.driver.url, "about:blank");
        }
        // The audit says so when the action that led there was made.
        core.driver.url = "https://shop.example/".into();
        let back = serde_json::from_value(json!({"op": "act", "action": "back"})).unwrap();
        let failure = core.call(back, None).err().unwrap();
        assert_eq!(failure.code, "url_refused");
        assert_eq!(failure.details["audit"]["dispatched"], true);
    }

    #[test]
    fn the_tab_list_shows_only_web_addresses() {
        let mut core = Core::new(Bare::default());
        for (url, listed) in [
            (
                "https://shop.example/pay",
                ("https://shop.example/pay", "Cart"),
            ),
            ("blob:https://shop.example/0f6e", ("", "")),
        ] {
            core.driver.url = url.into();
            let tab = &core.call(Call::Tabs, None).ok().unwrap().result["tabs"][0];
            assert_eq!(
                (tab["url"].as_str().unwrap(), tab["title"].as_str().unwrap()),
                listed
            );
            assert_eq!(core.driver.url, url);
        }
    }

    #[test]
    fn every_new_tab_is_told_of_but_only_with_a_web_address() {
        let opened = |url: &str| Event::NewTab {
            tab: "t2".into(),
            url: url.into(),
            opener: Some("t1".into()),
        };
        for (url, told) in [
            ("https://shop.example/pay", "https://shop.example/pay"),
            ("blob:https://shop.example/0f6e", ""),
            // Still loading: no address yet, or a blank page.
            ("", ""),
            ("about:blank", "about:blank"),
        ] {
            let mut core = Core::new(Bare {
                events: vec![opened(url)],
                ..Bare::default()
            });
            assert_eq!(core.settle().unwrap(), [opened(told)], "{url}");
        }
    }

    fn field_snapshot() -> Core<Bare> {
        let mut core = Core::new(Bare {
            typed: Some(Value::Null),
            ..Bare::default()
        });
        let frame = Frame {
            id: "F0".into(),
            parent: None,
            document: "D".into(),
        };
        core.snapshots.push_back(Snapshot {
            id: "s1".into(),
            tab: "t1".into(),
            refs: vec![Ref {
                frame,
                index: 0,
                number: 1,
                role: "textbox".into(),
                name: "Name".into(),
                origin: "https://shop.example".into(),
            }],
        });
        core
    }

    #[test]
    fn an_upload_cannot_borrow_another_tabs_site() {
        let mut core = field_snapshot();
        core.snapshots[0].tab = "t2".into();
        core.snapshots[0].refs[0].origin = "opaque".into();
        core.driver.url = "https://shop.example".into();
        let pin = core.pin(Some("s1"), "e1", true);
        let error = pin.unwrap_err();
        assert_eq!(error.code, "stale_snapshot");
        assert!(error.message.contains("Switch back"));
    }

    #[test]
    fn upload_pin_names_the_receiving_frame_and_expires_with_its_document() {
        let mut core = field_snapshot();
        core.last_shown = Some("s1".into());
        core.snapshots[0].refs[0].origin = "https://files.example".into();
        core.driver.url = "https://shop.example/secret?query".into();
        let pin = core.pin(None, "e1", true).unwrap();
        assert_eq!(pin["page"], "https://shop.example");
        assert_eq!(pin["origin"], "https://files.example");
        assert_eq!(pin["snapshot"], "s1");
        core.last_shown = None;
        core.driver.documents.push_back("replacement".into());
        let result = core.bound(pin["snapshot"].as_str(), "e1");
        assert_eq!(result.unwrap_err().code, "stale_snapshot");
    }

    #[test]
    fn paced_press_checks_the_document_and_target_after_focus() {
        for (document, redirect, expected) in [
            ("D", false, None),
            ("other", false, Some("stale_snapshot")),
            ("D", true, Some("not_focused")),
        ] {
            let mut core = field_snapshot();
            core.driver.documents = ["D".into(), document.into()].into();
            core.driver.redirect = redirect;
            let result = core.dispatch(Action::Press, "s1", 0, Some("Enter"));
            assert_eq!(result.err().map(|e| e.code).as_deref(), expected);
        }
    }

    #[test]
    fn safari_rechecks_the_page_before_a_delayed_click() {
        for action in [Action::Click, Action::Type, Action::Press] {
            let mut core = field_snapshot();
            core.snapshots[0].refs[0].frame.document = "https://shop.example D".into();
            core.driver
                .documents
                .push_back("https://bank.example D".into());
            let result = core.dispatch(action, "s1", 0, Some("Enter"));
            assert!(!core.driver.clicked);
            assert_eq!(result.unwrap_err().code, "stale_snapshot");
        }
    }

    #[test]
    fn a_value_set_by_focus_does_not_count_as_typing() {
        let mut core = field_snapshot();
        core.driver.rejects_keys = true;
        let result = core.dispatch(Action::Type, "s1", 0, Some("abc"));
        assert_eq!(result.unwrap_err().code, "type_failed");
    }

    #[test]
    fn typing_stops_if_the_field_disappears_before_the_keys() {
        let mut core = field_snapshot();
        core.driver.replaced = true;
        let result = core.dispatch(Action::Type, "s1", 0, Some("Ada"));
        assert_eq!(result.unwrap_err().code, "stale_snapshot");
        assert_eq!(core.driver.typed, Some(Value::Null));
    }

    #[test]
    fn a_field_the_engine_cannot_see_focused_still_gets_its_value() {
        let mut core = field_snapshot();
        core.dispatch(Action::Type, "s1", 0, Some("Ada \"Lovelace\", 1815"))
            .unwrap();
        assert_eq!(core.driver.typed, Some(json!("Ada \"Lovelace\", 1815")));
        // A line break presses Enter, which a set value can't: it stays refused.
        let failure = core
            .dispatch(Action::Type, "s1", 0, Some("for Ada\n"))
            .unwrap_err();
        assert_eq!(failure.code, "not_focused");
        assert_eq!(core.driver.typed, Some(json!("Ada \"Lovelace\", 1815")));
        // A page that replaced the one the ref was read in never gets the text.
        core.snapshots[0].refs[0].origin = "https://other.example".into();
        let failure = core
            .dispatch(Action::Type, "s1", 0, Some("123456"))
            .unwrap_err();
        assert_eq!(failure.code, "stale_snapshot");
        // A password field never gets its value from the page's own script.
        core.snapshots[0].refs[0].origin = "https://shop.example".into();
        core.driver.secret = true;
        let failure = core
            .dispatch(Action::Type, "s1", 0, Some("hunter2"))
            .unwrap_err();
        assert_eq!(failure.code, "not_focused");
        assert_eq!(core.driver.typed, Some(json!("Ada \"Lovelace\", 1815")));
        assert_eq!(core.driver.typed, Some(json!("Ada \"Lovelace\", 1815")));
    }

    #[test]
    fn a_missing_capability_is_refused_before_dispatch_and_audited() {
        // Every driver method that would dispatch panics: refusing must come first.
        let mut core = Core::new(Bare {
            url: "https://shop.example/cart?id=7".into(),
            ..Bare::default()
        });
        for (call, capability) in [
            (Call::Eval { script: "1".into() }, "eval"),
            (Call::Downloads, "downloads"),
            (
                Call::DownloadGet {
                    download: "d1".into(),
                },
                "downloads",
            ),
        ] {
            let failure = core.call(call, None).err().unwrap();
            assert_eq!(
                (failure.exit, failure.code.as_str()),
                (Exit::Failed, "unsupported_capability")
            );
            assert_eq!(failure.details["capability"], capability);
            assert_eq!(
                failure.details["audit"],
                json!({"capability": capability, "tab": "t1", "origin": "https://shop.example"})
            );
        }
    }

    /// A page of `frames` frames, each read taking `each`, as a page
    /// under heavy load answers; within its own limit every time. Its
    /// first `replaced` reads land while its document is being replaced;
    /// if it `closes`, its frames are gone once they have.
    struct Slow {
        frames: usize,
        each: Duration,
        replaced: usize,
        closes: bool,
    }

    impl Driver for Slow {
        fn front(&mut self) -> Result<(), Failure> {
            unreachable!()
        }
        fn limit(&mut self, _: Option<Instant>) {}
        fn tabs(&mut self) -> Result<Vec<super::super::driver::Tab>, Failure> {
            Bare {
                url: "https://shop.example/cart?id=7".into(),
                ..Bare::default()
            }
            .tabs()
        }
        fn active_tab(&self) -> String {
            "t1".into()
        }
        fn dialog_open(&self) -> bool {
            false
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn frames(&mut self) -> Result<Vec<Frame>, Failure> {
            let frames = if self.closes && self.replaced == 0 {
                0
            } else {
                self.frames
            };
            Ok((0..frames)
                .map(|n| Frame {
                    id: format!("F{n}"),
                    parent: (n > 0).then(|| "F0".to_string()),
                    document: "D".into(),
                })
                .collect())
        }
        fn run(&mut self, _: &Frame, _: &str) -> Result<Value, Failure> {
            std::thread::sleep(self.each);
            if self.replaced > 0 {
                self.replaced -= 1;
                return Err(Failure::new(code::stale_snapshot, "replaced".into()));
            }
            Ok(
                json!({"origin": "https://shop.example", "url": "https://shop.example/", "elements": [], "text": "a page"}),
            )
        }
        fn settle(&mut self) -> Result<Vec<Event>, Failure> {
            Ok(Vec::new())
        }
        fn new_tab(&mut self, _: Option<&str>) -> Result<String, Failure> {
            unreachable!()
        }
        fn switch_tab(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn close_tab(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn navigate(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn back(&mut self) -> Result<bool, Failure> {
            unreachable!()
        }
        fn call(&mut self, _: &Frame, _: &str, _: Vec<Value>) -> Result<Value, Failure> {
            unreachable!()
        }
        fn holds_focus(&mut self, _: &Frame) -> Result<bool, Failure> {
            Ok(true)
        }
        fn reaches(&mut self, _: &Frame, _: f64, _: f64) -> Result<bool, Failure> {
            unreachable!()
        }
        fn frame_offset(&mut self, _: &Frame) -> Result<(f64, f64), Failure> {
            unreachable!()
        }
        fn click(&mut self, _: f64, _: f64) -> Result<(), Failure> {
            unreachable!()
        }
        fn type_text(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn select_all(&mut self) -> Result<(), Failure> {
            unreachable!()
        }
        fn press(&mut self, _: &str) -> Result<(), Failure> {
            unreachable!()
        }
        fn wheel(&mut self, _: f64, _: f64, _: f64) -> Result<(), Failure> {
            unreachable!()
        }
        fn answer_dialog(&mut self, _: bool, _: Option<&str>) -> Result<(), Failure> {
            unreachable!()
        }
        fn eval(&mut self, _: &str) -> Result<Value, Failure> {
            unreachable!()
        }
        fn set_files(
            &mut self,
            _: &Frame,
            _: &str,
            _: &[std::path::PathBuf],
        ) -> Result<(), Failure> {
            unreachable!()
        }
        fn upload_folder(&self) -> std::path::PathBuf {
            unreachable!()
        }
        fn downloads(&mut self) -> Result<Vec<super::super::driver::Download>, Failure> {
            unreachable!()
        }
        fn download_file(
            &mut self,
            _: &str,
        ) -> Result<(super::super::driver::Download, std::path::PathBuf), Failure> {
            unreachable!()
        }
        fn screenshot(&mut self) -> Result<(Value, Vec<u8>), Failure> {
            unreachable!()
        }
        fn close(&mut self) -> Value {
            unreachable!()
        }
    }

    #[test]
    fn a_reading_ends_with_its_calls_time_and_says_what_it_left_out() {
        // Each frame answers in its own time, but 40 of them take 2 s: a
        // call given 400 ms reads what fits and says the rest is missing.
        let mut core = Core::new(Slow {
            frames: 40,
            each: Duration::from_millis(50),
            replaced: 0,
            closes: false,
        });
        let started = Instant::now();
        core.limit(started + Duration::from_millis(400));
        let observed = core
            .call(
                Call::Observe {
                    tab: None,
                    scope: None,
                },
                None,
            )
            .unwrap()
            .result;
        // Soon after its 400 ms, on a slow machine too; reading on would take 2 s.
        let took = started.elapsed();
        assert!(took < Duration::from_secs(1), "took {took:?}");
        assert_eq!(observed["truncated"], true);
        let read = observed["frames"].as_array().unwrap().len();
        assert!((1..40).contains(&read), "{read} frames read");
    }

    #[test]
    fn a_snapshot_reads_at_most_max_frames() {
        let mut core = Core::new(Slow {
            frames: MAX_FRAMES + 30,
            each: Duration::ZERO,
            replaced: 0,
            closes: false,
        });
        core.limit(Instant::now() + CALL);
        let observed = core
            .call(
                Call::Observe {
                    tab: None,
                    scope: None,
                },
                None,
            )
            .unwrap()
            .result;
        assert_eq!(observed["truncated"], true);
        assert_eq!(observed["frames"].as_array().unwrap().len(), MAX_FRAMES);
    }

    #[test]
    fn a_text_wait_goes_on_through_a_page_being_replaced() {
        // A form sent while the wait polls: reads that land as the next page
        // replaces this one are "not yet", as a page without the text is,
        // until the text, the deadline, or the tab losing its page.
        // Each ends no sooner than `at_least` and well inside 2 s.
        for (replaced, closes, text, met, at_least) in [
            (2, false, "a page", Ok(true), 0),
            (usize::MAX, false, "a page", Ok(false), 1000),
            (0, false, "not on the page", Ok(false), 1000),
            (1, true, "a page", Err("browser_gone"), 0),
        ] {
            let mut core = Core::new(Slow {
                frames: 1,
                each: Duration::ZERO,
                replaced,
                closes,
            });
            core.limit(Instant::now() + CALL);
            let started = Instant::now();
            let waited = core.call(
                Call::Wait {
                    condition: Condition::Text { text: text.into() },
                    within_ms: 1000,
                },
                None,
            );
            let case = format!("{replaced} replaced, closes {closes}, {text:?}");
            let waited = waited
                .map(|done| done.result)
                .map_err(|failure| failure.code);
            assert_eq!(
                waited,
                met.map(|met| json!({"met": met})).map_err(String::from),
                "{case}"
            );
            let took = started.elapsed();
            assert!(
                (Duration::from_millis(at_least)..Duration::from_secs(2)).contains(&took),
                "{case}: took {took:?}"
            );
        }
    }
}
