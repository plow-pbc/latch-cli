//! The worker's half of plans and checks: `find`'s candidates, the
//! readings the host needs to judge a sentence or a consequential action,
//! the waits for typed conditions, and the pinning of a plan's refs. The
//! decision model itself runs in the host.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{Core, TEXT_CHARS, document_key};
use crate::browser::driver::{Driver, Frame};
use crate::failure::{Failure, code};
use crate::state::to_hex;

/// The most page lines a judgement gets.
const MAX_LINES: usize = 120;
/// The most page lines a plan's answer shows, and the most on-screen
/// lines a decision gets.
const PAGE_LINES: usize = 40;
/// The most page lines a decision may quote as evidence, on-screen ones
/// included.
const VIEW_LINES: usize = 100;
/// The most field lines a frame gives a judgement, and a decision gets.
const FIELD_LINES: usize = 40;
/// The longest page line a decision gets.
const LINE_CHARS: usize = 160;
/// How often a wait looks again.
const POLL: Duration = Duration::from_millis(250);

/// A typed condition, decided by latch's own code.
#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    /// The page's origin is `origin`.
    Origin { origin: String },
    /// `path` is part of the page's path (never its host or query).
    Path { path: String },
    /// The page's query has parameter `name` with `value`.
    Query { name: String, value: String },
    /// The page's text holds `text`.
    Text { text: String },
    /// A field holds `value`, or is `checked` / `unchecked`.
    Field {
        snapshot: Option<String>,
        target: String,
        value: String,
    },
    /// An element is `visible`, `hidden`, `enabled`, `disabled`,
    /// `checked`, `unchecked` or `gone`.
    Ref {
        snapshot: Option<String>,
        target: String,
        state: String,
    },
    /// A download not among `besides` has completed.
    Download { besides: Vec<String> },
}

const STATES: [&str; 7] = [
    "visible",
    "hidden",
    "enabled",
    "disabled",
    "checked",
    "unchecked",
    "gone",
];

/// Names compare whole, with case and runs of spaces ignored: never "contains".
fn same_name(a: &str, b: &str) -> bool {
    let flat = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    flat(a) == flat(b)
}

impl<D: Driver> Core<D> {
    /// The elements with `role` whose name is exactly `name`, in a
    /// snapshot the agent may act on.
    pub(super) fn resolve(
        &mut self,
        role: &str,
        name: &str,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        self.no_dialog()?;
        let mut result = self.page(audit)?;
        let reading = self.read(None)?;
        let mut candidates = Vec::new();
        for element in &reading.elements {
            // latch never targets a password or secret field.
            if element["secret"] == true || element["filled"] == true {
                continue;
            }
            if element["role"] != role
                || !same_name(element["name"].as_str().unwrap_or_default(), name)
            {
                continue;
            }
            let mut candidate = Map::new();
            for key in [
                "ref", "role", "name", "row", "value", "checked", "disabled", "frame",
            ] {
                if !element[key].is_null() {
                    candidate.insert(key.into(), element[key].clone());
                }
            }
            candidates.push(Value::Object(candidate));
        }
        result.insert("snapshot".into(), json!(reading.snapshot));
        result.insert("candidates".into(), json!(candidates));
        if reading.truncated {
            result.insert("truncated".into(), json!(true));
        }
        Ok(Value::Object(result))
    }

    /// Each of `targets` as its snapshot listed it: `{"role", "name"}`, or
    /// `null` for a ref or snapshot it doesn't know.
    pub(super) fn named(&mut self, targets: &[super::Named]) -> Value {
        let latest = self.last_shown.clone();
        // Nearby controls often name the item a generic button acts on.
        let mut around = Vec::new();
        let mut button = None;
        let named: Vec<Value> = targets
            .iter()
            .map(|named| {
                let number = named.target.strip_prefix('e')?.parse::<usize>().ok()?;
                let id = named.snapshot.as_deref().or(latest.as_deref())?;
                let found = self.snapshot(id).ok()?;
                let at = found.refs.iter().position(|r| r.number == number)?;
                let r = &found.refs[at];
                if r.role == "button" {
                    button = Some(named);
                }
                for other in found.refs.iter().skip(at.saturating_sub(5)).take(11) {
                    if around.len() == 12 {
                        break;
                    }
                    if other.frame.id == r.frame.id
                        && other.number != number
                        && !other.name.is_empty()
                        && !around.contains(&other.name)
                    {
                        around.push(other.name.clone());
                    }
                }
                Some(json!({"role": r.role, "name": r.name}))
            })
            .map(|named| named.unwrap_or(Value::Null))
            .collect();
        // Review pages often show the recipient and total as plain text.
        // Use the same region and non-secret fields as confirmation.
        if let Some(button) = button
            && let Ok(read) = self.review(
                button.snapshot.as_deref(),
                &button.target,
                false,
                !self.driver.reader_in_page(),
                None,
                &mut Map::new(),
            )
        {
            for line in strings(&read["lines"]).iter().take(8) {
                if let Some(text) = crate::redact::history_text(line)
                    && !around.contains(&text)
                {
                    around.push(text);
                }
            }
            if read["acts_on"]["role"] == "form" {
                around.extend(strings(&read["values"]).into_iter().take(4));
            }
        }
        json!({"named": named, "around": around})
    }

    /// The snapshot `target` is read in, if it holds that ref. The page
    /// may have moved on since; that is checked when the step runs.
    pub(super) fn pin(&mut self, snapshot: Option<&str>, target: &str) -> Result<Value, Failure> {
        let number = target
            .strip_prefix('e')
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| Failure::new(code::bad_target, format!("{target:?} is not a ref")))?;
        let latest = self.last_shown.clone();
        let id = snapshot.or(latest.as_deref()).ok_or_else(super::stale)?;
        let found = self.snapshot(id)?;
        if !found.refs.iter().any(|r| r.number == number) {
            return Err(Failure::new(
                code::no_such_target,
                format!("snapshot {id} has no {target}"),
            ));
        }
        Ok(json!({"snapshot": id}))
    }

    /// What acting on `target` would act on: the element, or for Enter its
    /// form's submit control (else the form); the lines of the form or
    /// section around it, which name the item, amount or recipient; the
    /// page's title; and the document and element identity a confirmation
    /// is bound to. With `fields`, the fields it submits as the judge is
    /// shown them (`values`), and the state of every control it submits,
    /// and where to, hashed (`values_print`): the values themselves stay
    /// here.
    pub(super) fn review(
        &mut self,
        snapshot: Option<&str>,
        target: &str,
        enter: bool,
        fields: bool,
        point: Option<(&mut super::Located, bool)>,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        self.no_dialog()?;
        let page = self.page(audit)?;
        let (snapshot, position) = self.bound(snapshot, target)?;
        let (frame, index) = self.reference(&snapshot, position)?;
        let hit = if let Some((at, standing)) = &point
            && !self.driver.reader_in_page()
        {
            let (dx, dy) = self.driver.frame_offset(&frame)?;
            if !self.driver.reaches(&frame, at.x, at.y)? {
                return Err(Failure::new(
                    code::context_changed,
                    "The pointer no longer reaches the frame.".into(),
                ));
            }
            Some(json!([at.x - dx, at.y - dy, standing]))
        } else {
            None
        };
        let read = self.driver.run(
            &frame,
            &format!(
                "__latch.review({snapshot:?}, {index}, {enter}, {fields}, {})",
                json!(hit)
            ),
        )?;
        if read.is_null() {
            if hit.is_some() {
                return Err(Failure::new(
                    code::context_changed,
                    "The pointer no longer reaches the reviewed control.".into(),
                ));
            }
            return Err(super::stale());
        }
        let mut reviewed = json!({
            "snapshot": snapshot,
            "ref": target,
            "document": document_key(&frame),
            "isolated_top": frame.parent.is_none() && !self.driver.reader_in_page(),
            "uid": read["uid"],
            "region": read["region"],
            "element": read["element"],
            "acts_on": read["acts_on"],
            "lines": read["lines"],
            "secret": read["secret"],
            "title": page["title"],
            "url": page["url"],
        });
        // A page that can reach the reader could fake its review: what is
        // judged and bound is then what the engine shows from outside it.
        if self.driver.reader_in_page() {
            let at = self.locate(&snapshot, position)?;
            let witness = self.driver.witness(at.x, at.y)?;
            if let Some((point, _)) = point {
                *point = at;
            }
            reviewed["lines"] = witness["lines"].clone();
            reviewed["witness"] = witness;
        }
        if fields {
            if !enter
                && reviewed["isolated_top"] == true
                && let Some(payment) = payment_form(&read["sent"], &page["url"])
            {
                reviewed["payment"] = payment;
            }
            let (values, complete) = value_lines(&read["submitted"]);
            reviewed["complete_fields"] = json!(complete && read["complete"] == true);
            reviewed["native_button"] = read["nativeButton"].clone();
            reviewed["same_origin"] = read["sent"]["sameOrigin"].clone();
            reviewed["values"] = json!(values);
            reviewed["values_print"] =
                json!(to_hex(&Sha256::digest(read["sent"].to_string().as_bytes())));
        }
        Ok(reviewed)
    }

    /// Where the page is, its first lines and an element list the agent
    /// sees: what a list's answer ends with.
    pub(super) fn glance(&mut self, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        let mut result = self.page(audit)?;
        if self.driver.dialog_open() {
            result.insert("blocked_by_dialog".into(), json!(true));
            return Ok(Value::Object(result));
        }
        result.insert("lines".into(), json!(self.first_lines(PAGE_LINES)?));
        self.read(None)?.into_json(&mut result);
        Ok(Value::Object(result))
    }

    /// The page's first `count` lines.
    pub(super) fn first_lines(&mut self, count: usize) -> Result<Vec<String>, Failure> {
        let main = self.main_frame()?;
        let text = self
            .driver
            .run(&main, &format!("__latch.text({TEXT_CHARS})"))?;
        Ok(text["text"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(count)
            .map(str::to_string)
            .collect())
    }

    /// The page's lines, then its non-secret fields as lines, for a judgement.
    pub(super) fn lines(&mut self, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
        self.no_dialog()?;
        let page = self.page(audit)?;
        let main = self.main_frame()?;
        let text = self
            .driver
            .run(&main, &format!("__latch.text({TEXT_CHARS})"))?;
        let lines: Vec<&str> = text["text"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(MAX_LINES)
            .collect();
        let fields = self.field_lines()?;
        let (origin, path) = super::origin_and_path(page["url"].as_str().unwrap_or_default());
        Ok(json!({
            "page": {"origin": origin, "path": path, "title": page["title"]},
            "lines": lines,
            "fields": fields,
        }))
    }

    /// Every frame's non-secret fields as lines (`combobox "Size": "Large"`).
    fn field_lines(&mut self) -> Result<Vec<String>, Failure> {
        let mut fields = Vec::new();
        for frame in self.driver.frames()? {
            if let Ok(listed) = self
                .driver
                .run(&frame, &format!("__latch.fields({FIELD_LINES})"))
            {
                fields.extend(
                    listed
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|line| line.as_str().map(str::to_string)),
                );
            }
        }
        Ok(fields)
    }

    /// The page as one pass of an instruction step sees it, in a snapshot
    /// of latch's own: its elements, each with the kind of input it takes,
    /// a dropdown's options, its form and whether something covers it; the
    /// lines on screen (with `step`, whether each was written since that
    /// step began: `fresh`), then the page's other lines; its fields as lines;
    /// the scroll position; a CAPTCHA or password field on it; every
    /// element as a fill sees it (`controls`, for the page's offers and
    /// latch's suggestions); and `state`,
    /// which changes whenever the document, a field, the lines on screen or
    /// the scroll position does.
    pub(super) fn view(
        &mut self,
        step: Option<&str>,
        begin: bool,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        self.no_dialog()?;
        let mut result = self.page(audit)?;
        let wall = self.wall()?;
        let reading = self.read(None)?;
        let refs: Vec<(Frame, usize)> = self
            .snapshot(&reading.snapshot)?
            .refs
            .iter()
            .map(|r| (r.frame.clone(), r.index))
            .collect();
        let mut extras: HashMap<String, Vec<Value>> = HashMap::new();
        for (frame, _) in &refs {
            if !extras.contains_key(&frame.id) {
                let found = self
                    .driver
                    .run(frame, &format!("__latch.viewOf({:?})", reading.snapshot))
                    .ok()
                    .and_then(|found| found.as_array().cloned())
                    .unwrap_or_default();
                extras.insert(frame.id.clone(), found);
            }
        }
        let mut elements = reading.elements;
        for (element, (frame, index)) in elements.iter_mut().zip(&refs) {
            let Some(extra) = extras.get(&frame.id).and_then(|found| found.get(*index)) else {
                continue;
            };
            for (key, value) in extra.as_object().into_iter().flatten() {
                element[key] = value.clone();
            }
        }
        let main = self.main_frame()?;
        let screen = self.driver.run(
            &main,
            &format!("__latch.screenView({PAGE_LINES}, {}, {begin})", json!(step)),
        )?;
        let on_screen = strings(&screen["lines"]);
        let mut seen: HashSet<String> = on_screen.iter().cloned().collect();
        let mut lines = Vec::new();
        for line in self.first_lines(usize::MAX)? {
            if on_screen.len() + lines.len() >= VIEW_LINES {
                break;
            }
            let line = clip(&line, LINE_CHARS);
            if seen.insert(line.clone()) {
                lines.push(line);
            }
        }
        let mut fields = self.field_lines()?;
        fields.truncate(FIELD_LINES);
        let scroll = self.driver.run(&main, "__latch.scroll()")?;
        let document = document_key(&main);
        let state = page_state(&document, &fields, &on_screen, &scroll["y"]);
        result.insert("snapshot".into(), json!(reading.snapshot));
        result.insert("document".into(), json!(document));
        result.insert("elements".into(), json!(elements));
        if reading.truncated {
            result.insert("truncated".into(), json!(true));
        }
        result.insert("on_screen".into(), json!(on_screen));
        if step.is_some() {
            result.insert("fresh".into(), screen["fresh"].clone());
        }
        result.insert("lines".into(), json!(lines));
        result.insert("fields".into(), json!(fields));
        result.insert("scroll".into(), scroll);
        result.insert("wall".into(), json!(wall));
        let controls = self.inventory(&reading.snapshot)?;
        result.insert("controls".into(), controls["controls"].clone());
        result.insert("state".into(), json!(state));
        Ok(Value::Object(result))
    }

    /// A CAPTCHA's frame shown on the page now, or else a password field:
    /// what an instruction step stops at, or may sign in on. A CAPTCHA's
    /// frame shows where the middle of its viewport is on screen and the
    /// pages around it draw nothing over it there.
    fn wall(&mut self) -> Result<Option<&'static str>, Failure> {
        let mut login = false;
        for frame in self.driver.frames()? {
            let Ok(found) = self.driver.run(&frame, "__latch.wall()") else {
                continue;
            };
            if let (Some(x), Some(y)) = (
                found["captcha"]["x"].as_f64(),
                found["captcha"]["y"].as_f64(),
            ) && let Ok((dx, dy)) = self.driver.frame_offset(&frame)
                && let Ok(true) = self.driver.reaches(&frame, x + dx, y + dy)
            {
                return Ok(Some("captcha"));
            }
            login |= found["password"] == true;
        }
        Ok(login.then_some("login"))
    }

    pub(super) fn wait(
        &mut self,
        condition: Condition,
        within_ms: u64,
        audit: &mut Map<String, Value>,
    ) -> Result<Value, Failure> {
        self.page(audit)?;
        if let Condition::Ref { state, .. } = &condition
            && !STATES.contains(&state.as_str())
        {
            return Err(Failure::new(
                code::bad_arguments,
                format!("--state is one of {}", STATES.join(", ")),
            ));
        }
        let deadline = Instant::now() + Duration::from_millis(within_ms);
        let mut events = Vec::new();
        loop {
            let mut result = Map::new();
            if self.driver.dialog_open() {
                result.insert("met".into(), json!(false));
                result.insert("blocked_by_dialog".into(), json!(true));
                result.insert("events".into(), json!(events));
                return Ok(Value::Object(result));
            }
            let (met, done, detail) = self.holds(&condition)?;
            if met || done || Instant::now() >= deadline {
                result.insert("met".into(), json!(met));
                if let Some(detail) = detail {
                    result.extend(detail.as_object().cloned().unwrap_or_default());
                }
                if !events.is_empty() {
                    result.insert("events".into(), json!(events));
                }
                return Ok(Value::Object(result));
            }
            std::thread::sleep(POLL);
            events.extend(self.settle()?);
        }
    }

    /// Whether `condition` holds now; whether waiting longer can't help
    /// (its element is from a page that is gone); and what to report.
    fn holds(&mut self, condition: &Condition) -> Result<(bool, bool, Option<Value>), Failure> {
        match condition {
            Condition::Origin { .. } | Condition::Path { .. } | Condition::Query { .. } => {
                let mut ignored = Map::new();
                let page = self.page(&mut ignored)?;
                let url = url::Url::parse(page["url"].as_str().unwrap_or_default()).ok();
                Ok((url.is_some_and(|url| at(&url, condition)), false, None))
            }
            Condition::Text { text } => {
                let main = self.main_frame()?;
                // A page being replaced holds no text yet; the next poll
                // reads the one that replaces it.
                let Some(page) = self.in_frame(&main, &format!("__latch.text({TEXT_CHARS})"))?
                else {
                    return Ok((false, false, None));
                };
                Ok((
                    page["text"]
                        .as_str()
                        .unwrap_or_default()
                        .contains(text.as_str()),
                    false,
                    None,
                ))
            }
            Condition::Field {
                snapshot,
                target,
                value,
            } => {
                let Some(element) = self.element_now(snapshot.as_deref(), target)? else {
                    return Ok((false, true, Some(json!({"stale": true}))));
                };
                if element["secret"] == true || element["filled"] == true {
                    return Err(Failure::new(
                        code::secret_field,
                        "that is a password or secret field; latch never reads one back".into(),
                    ));
                }
                let met = match value.as_str() {
                    "checked" => element["checked"] == true,
                    "unchecked" => element["checked"] == false,
                    want => element["value"].as_str().unwrap_or_default() == want,
                };
                Ok((met, false, None))
            }
            Condition::Ref {
                snapshot,
                target,
                state,
            } => {
                let element = self.element_now(snapshot.as_deref(), target)?;
                let Some(element) = element else {
                    let gone = state == "gone" || state == "hidden";
                    return Ok((gone, true, (!gone).then(|| json!({"stale": true}))));
                };
                let met = match state.as_str() {
                    "visible" => element["hidden"] != true,
                    "hidden" => element["hidden"] == true,
                    "enabled" => element["disabled"] != true,
                    "disabled" => element["disabled"] == true,
                    "checked" => element["checked"] == true,
                    "unchecked" => element["checked"] == false,
                    _ => false,
                };
                Ok((met, false, None))
            }
            Condition::Download { besides } => {
                let done = self
                    .driver
                    .downloads()?
                    .into_iter()
                    .find(|d| d.state == "completed" && !besides.contains(&d.download));
                Ok(match done {
                    Some(d) => (true, false, Some(json!({"download": d.download}))),
                    None => (false, false, None),
                })
            }
        }
    }

    /// The element `target` names as it is now, or `None` once its page is gone.
    fn element_now(
        &mut self,
        snapshot: Option<&str>,
        target: &str,
    ) -> Result<Option<Value>, Failure> {
        match self.bound(snapshot, target) {
            Ok((snapshot, position)) => match self.element(&snapshot, position) {
                Ok(element) => Ok(Some(element)),
                Err(failure) if failure.code == "stale_snapshot" => Ok(None),
                Err(failure) => Err(failure),
            },
            Err(failure) if failure.code == "stale_snapshot" => Ok(None),
            Err(failure) => Err(failure),
        }
    }
}

/// The page's state as the repeat guard compares it: the same document,
/// field values, lines on screen and scroll position hash the same.
fn page_state(document: &str, fields: &[String], on_screen: &[String], scroll_y: &Value) -> String {
    let state = json!([document, fields, on_screen, scroll_y]);
    to_hex(&Sha256::digest(state.to_string().as_bytes()))
}

pub fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|line| line.as_str().map(str::to_string))
        .collect()
}

/// `line` cut to `max` characters, the cut marked.
fn clip(line: &str, max: usize) -> String {
    if line.chars().count() <= max {
        return line.to_string();
    }
    let kept: String = line.chars().take(max - 1).collect();
    format!("{kept}…")
}

/// The most of a field's text the judge is shown.
const VALUE_CHARS: usize = 4000;
/// The most fields the judge is shown.
const VALUE_FIELDS: usize = 20;

/// The fields an action submits (`__latch.review`'s `submitted`) as lines:
/// the first [`VALUE_FIELDS`], each text cut to [`VALUE_CHARS`], saying so.
fn value_lines(submitted: &Value) -> (Vec<String>, bool) {
    let Some(all) = submitted.as_array() else {
        return (vec![], false);
    };
    let mut complete = all.len() <= VALUE_FIELDS;
    let mut lines: Vec<String> = all
        .iter()
        .take(VALUE_FIELDS)
        .map(|field| {
            let label = field["label"].as_str().unwrap_or_default();
            let Some(text) = field["text"].as_str() else {
                return format!("{label}: {}", field["state"].as_str().unwrap_or_default());
            };
            let count = text.chars().count();
            let kept: String = text.chars().take(VALUE_CHARS).collect();
            let mut line = format!("{label}: {}", json!(kept));
            if count > VALUE_CHARS {
                complete = false;
                line.push_str(&format!(" (cut short: the field holds {count} characters)"));
            }
            line
        })
        .collect();
    if all.len() > VALUE_FIELDS {
        let more = all.len() - VALUE_FIELDS;
        lines.push(format!("({more} more fields not shown)"));
    }
    (lines, complete)
}

/// The reviewed payment endpoint accepts a native POST to itself with
/// exactly these controls. Labels, nearby text and hidden values cannot
/// substitute for the submitted fields. The guard binds the entire form.
fn payment_form(sent: &Value, page: &Value) -> Option<Value> {
    let url = page.as_str()?;
    if sent["utf8"] != true
        || sent["dirname"] != false
        || sent["form"].is_null()
        || sent["by"] != 4
        || sent["to"]
            != json!([
                null, null, null, "post", null, null, null, null, null, null, url, url
            ])
    {
        return None;
    }
    let [payee, purpose, cents, count, button] = sent["state"].as_array()?.as_slice() else {
        return None;
    };
    if *button != json!(["", "submit", false, null, ["", null]]) {
        return None;
    }
    let text = |field: &Value, name: &str| {
        let value = field[4][0].as_str()?;
        (*field == json!([name, "text", false, null, [value, null]])).then(|| value.to_owned())
    };
    let number = |field: &Value, name: &str| {
        let raw = text(field, name)?;
        let n = raw.parse::<u64>().ok()?;
        (n.to_string() == raw).then_some(n)
    };
    Some(json!(crate::gate::PaymentTerms {
        payee: text(payee, "payee")?,
        purpose: text(purpose, "purpose")?,
        usd_cents: number(cents, "usd_cents")?,
        payments: number(count, "payments")?
    }))
}

/// The terms include visible labels, even when their submitted values are unchanged.
pub fn standing_context(reviewed: &Value) -> String {
    let shown = json!([
        fingerprint(reviewed, false),
        reviewed["values"],
        reviewed["complete_fields"],
        reviewed["native_button"]
    ]);
    to_hex(&Sha256::digest(shown.to_string().as_bytes()))
}

/// What a reviewed context (`Core::review`) binds an action to, hashed:
/// the URL, the document, the element (its identity and state), what it
/// acts on and what the engine itself shows there (`witness`, whose text
/// stays bound even for a confirmation), and either the element's row, the part of the page its lines
/// are read from, its title and every line as they are, or, for a
/// confirmation (`form`), every value its action submits and where, so
/// text the page changes on its own leaves it valid. A confirmation, and
/// an action judged on that context, hold only while it is unchanged.
pub fn fingerprint(reviewed: &Value, form: bool) -> String {
    let mut element = reviewed["element"].clone();
    let row = element.as_object_mut().and_then(|e| e.remove("row"));
    let context = if form {
        json!([reviewed["values_print"], reviewed["payment"]])
    } else {
        json!([
            row,
            reviewed["region"],
            reviewed["title"],
            reviewed["lines"]
        ])
    };
    let bound = json!([
        reviewed["url"],
        reviewed["document"],
        reviewed["isolated_top"],
        reviewed["uid"],
        element,
        reviewed["acts_on"],
        reviewed["witness"],
        context
    ]);
    to_hex(&Sha256::digest(bound.to_string().as_bytes()))
}

/// Whether the page at `url` meets a URL condition, by component: the
/// origin whole, the path alone (never the host or query), one query
/// parameter.
fn at(url: &url::Url, condition: &Condition) -> bool {
    match condition {
        Condition::Origin { origin } => {
            url::Url::parse(origin).is_ok_and(|want| want.origin() == url.origin())
        }
        Condition::Path { path } => url.path().contains(path.as_str()),
        Condition::Query { name, value } => url
            .query_pairs()
            .any(|(n, v)| n == name.as_str() && v == value.as_str()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chief_payment_uses_the_exact_post_not_the_button_label() {
        let url = json!("https://payments.example/review");
        let form = json!({"utf8":true,"dirname":false,"form":12,"by":4,"to":[null,null,null,"post",null,null,null,null,null,null,url,url],
            "state":[["payee","text",false,null,["vendor-12",null]],["purpose","text",false,null,["repair",null]],
            ["usd_cents","text",false,null,["8000",null]],["payments","text",false,null,["1",null]],
            ["","submit",false,null,["",null]]]});
        assert_eq!(
            payment_form(&form, &url).unwrap(),
            json!({"payee":"vendor-12","purpose":"repair","usd_cents":8000,"payments":1})
        );
        for (path, value) in [
            ("/utf8", json!(false)),
            ("/dirname", json!(true)),
            ("/to/6", json!("https://other.example/")),
            ("/by", json!(1)),
            ("/state/0/2", json!(true)),
            ("/state/2/4/0", json!("8e3")),
            ("/state/1/4", json!("(hidden)")),
        ] {
            let mut bad = form.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(payment_form(&bad, &url).is_none());
        }
        let mut extra = form;
        extra["state"].as_array_mut().unwrap().push(json!([
            "extra",
            "hidden",
            false,
            null,
            ["tip", null]
        ]));
        assert!(payment_form(&extra, &url).is_none());
    }

    #[test]
    fn names_match_whole_never_in_part() {
        assert!(same_name("New  expense", "new expense"));
        assert!(!same_name("New expense report", "New expense"));
        assert!(!same_name("Amount (USD)", "amount"));
    }

    #[test]
    fn url_checks_match_by_component() {
        let path = Condition::Path {
            path: "checkout".into(),
        };
        let url = |u: &str| url::Url::parse(u).unwrap();
        assert!(at(&url("https://shop.example/checkout?x=1"), &path));
        assert!(!at(&url("https://checkout.invalid/login"), &path));
        assert!(!at(
            &url("https://shop.example/login?next=checkout.html"),
            &path
        ));
        let origin = Condition::Origin {
            origin: "https://www.doordash.com".into(),
        };
        assert!(at(&url("https://www.doordash.com:443/store/1"), &origin));
        assert!(!at(&url("https://doordash.com/"), &origin));
        assert!(!at(&url("http://www.doordash.com/"), &origin));
        let query = Condition::Query {
            name: "q".into(),
            value: "salad bowl".into(),
        };
        assert!(at(
            &url("https://shop.example/s?page=2&q=salad+bowl"),
            &query
        ));
        assert!(!at(&url("https://shop.example/s?q=salad"), &query));
    }

    #[test]
    fn conditions_parse_from_the_hosts_lines() {
        let c: Condition =
            serde_json::from_value(json!({"kind": "field", "target": "e3", "value": "checked"}))
                .unwrap();
        assert!(matches!(c, Condition::Field { snapshot: None, .. }));
        let c: Condition =
            serde_json::from_value(json!({"kind": "download", "besides": ["d1"]})).unwrap();
        assert!(matches!(c, Condition::Download { .. }));
    }
}
