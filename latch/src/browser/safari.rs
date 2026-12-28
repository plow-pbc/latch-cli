//! The Safari driver: one tab in a window of the session's own in the
//! owner's signed-in Safari, read through Apple Events and `do JavaScript`
//! (main frame, page world) and driven by accessibility presses and keys
//! posted to Safari alone, paced like a person's. No eval, screenshots,
//! uploads, downloads or vault fill.

use std::ffi::c_void;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::{CFString, CFStringRef};
use serde_json::{Value, json};

use super::driver::{Download, Driver, Event, Frame, KEY_NAMES, Runtime, Tab};
use crate::failure::{Failure, code};

const READER: &str = include_str!("reader.js");

pub const PACE: Duration = Duration::from_secs(2);
pub const AFTER_LOAD: Duration = Duration::from_secs(5);
pub const ACTIONS: u32 = 40;
const PER_KEY: Duration = Duration::from_millis(80);
const WITNESS_LINES: usize = 60;
const WITNESS_NODES: usize = 2000;
/// Marks where the target is among a witness's lines, so two alike
/// controls in different rows are told apart.
const TARGET: &str = "▶ (the action's target)";
/// Roles whose text is what someone typed, kept out of a witness.
const FIELDS: [&str; 4] = [
    "AXTextField",
    "AXTextArea",
    "AXComboBox",
    "AXSecureTextField",
];
/// How long one Apple Event may take; a page dialog blocks `do JavaScript`.
const EVENT: Duration = Duration::from_secs(10);
const LOADING: Duration = Duration::from_secs(20);

/// Safari's side, one operation per run: `[op, window, tab, arg]` in, JSON out.
const JXA: &str = r#"
function run() {
  const [op, w, arg] = REQUEST;
  const s = Application('Safari');
  if (op === 'start') return JSON.stringify(s.windows.length);
  if (op === 'open') {
    const before = s.windows.id();
    s.Document().make();
    const opened = s.windows().filter(w => !before.includes(w.id()));
    if (opened.length !== 1) throw Error('ambiguous new Safari window');
    const win = opened[0];
    win.currentTab.url = 'about:blank';
    // Let the host retain this exact AX window across worker lifetimes.
    // The marker is only ever written to the initial blank document.
    try {
      s.doJavaScript('if (location.href === "about:blank") document.title = ' + JSON.stringify(arg), {in: win.currentTab});
    } catch (_) {}
    return JSON.stringify(win.id());
  }
  const win = s.windows.byId(w);
  const tab = win.currentTab;
  let out = null;
  switch (op) {
    case 'page': out = {url: tab.url() || '', title: tab.name() || ''}; break;
    case 'document': out = [s.doJavaScript(arg, {in: tab}), tab.url()]; break;
    case 'navigate': tab.url = arg; break;
    case 'js': out = s.doJavaScript(arg, {in: tab}); break;
    case 'raise': win.index = 1; break;
    case 'front': win.index = 1; s.activate(); break;
    case 'close': if (win.tabs.length !== 1) throw Error('window now shared'); win.close(); break;
  }
  return JSON.stringify(out === undefined ? null : out);
}
"#;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CFTypeRef;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCopyAttributeValue(e: CFTypeRef, name: CFStringRef, out: *mut CFTypeRef) -> i32;
    fn AXUIElementSetAttributeValue(e: CFTypeRef, name: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementPerformAction(e: CFTypeRef, action: CFStringRef) -> i32;
    fn AXUIElementCopyElementAtPosition(app: CFTypeRef, x: f32, y: f32, e: *mut CFTypeRef) -> i32;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CGEventCreateKeyboardEvent(s: *const c_void, key: u16, down: bool) -> CFTypeRef;
    fn CGEventKeyboardSetUnicodeString(event: CFTypeRef, length: usize, text: *const u16);
    fn CGEventSetFlags(event: CFTypeRef, flags: u64);
    fn CGEventPostToPid(pid: i32, event: CFTypeRef);
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

pub struct Safari {
    _display: crate::keep_awake::Idle,
    pid: i32,
    window: i64,
    pub(super) marker: Option<String>,
    original_tab: Option<CFType>,
    /// The session's window as accessibility sees it.
    ax: CFType,
    deadline: Option<Instant>,
    pace: Pace,
}

impl Safari {
    /// A window of the session's own in the owner's Safari, started in the
    /// background if it isn't running, on a blank page.
    pub fn launch() -> Result<Self, Failure> {
        if !trusted() {
            return Err(needs_setup(
                "Plow needs Accessibility to type and click in Safari: the host's owner \
                 switches it on in System Settings > Privacy & Security > Accessibility",
            ));
        }
        // A locked screen lists no new window to Accessibility, so the
        // session could never find its own.
        if screen_locked() {
            return Err(Failure::new(
                code::screen_locked,
                "unlock the host Mac before opening Safari. Latch keeps the display awake during a session but cannot unlock it".into(),
            ));
        }
        let display = crate::keep_awake::Idle::display()
            .ok_or_else(|| failed("macOS refused to keep the display awake for Safari".into()))?;
        // An Apple Event starts Safari if it isn't running, without showing it.
        jxa(json!(["start", 0, null]), Instant::now() + EVENT)?;
        let pid = safari_pid().ok_or_else(|| failed("Safari is not running".into()))?;
        let app = ax_app(pid);
        let before = ax_children(&app, "AXWindows");
        let marker = format!("Latch-{:032x}", rand::random::<u128>());
        let window = jxa(json!(["open", 0, marker]), Instant::now() + EVENT)?
            .as_i64()
            .ok_or_else(|| failed("Safari opened no window".into()))?;
        // The session's window is the one accessibility didn't list before.
        let started = Instant::now();
        let ax = loop {
            let mut windows = ax_children(&app, "AXWindows").into_iter();
            match windows.find(|w| !before.iter().any(|b| same(b, w))) {
                Some(new) => break new,
                None if started.elapsed() > EVENT => {
                    // Never leave the owner a window no session holds.
                    jxa(json!(["close", window, null]), Instant::now() + EVENT)?;
                    return Err(failed("no new window".into()));
                }
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        // Safari can expose its AX window before its title has updated.
        let until = Instant::now() + Duration::from_millis(500);
        while !marked(&ax, &marker) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(25));
        }
        let original_tab = single_tab(&ax).filter(|_| marked(&ax, &marker));
        Ok(Safari {
            _display: display,
            pid,
            window,
            marker: original_tab.is_some().then_some(marker),
            original_tab,
            ax,
            deadline: None,
            pace: Pace::default(),
        })
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    fn by(&self, wait: Duration) -> Instant {
        let wanted = Instant::now() + wait;
        self.deadline
            .map_or(wanted, |deadline| wanted.min(deadline))
    }

    fn safari(&self, op: &str, arg: Value) -> Result<Value, Failure> {
        jxa(json!([op, self.window, arg]), self.by(EVENT))
    }

    /// Runs `script` in the active tab's page and answers its JSON value.
    fn js(&self, script: &str) -> Result<Value, Failure> {
        let wrapped = format!(
            "JSON.stringify((() => {{ try {{ return {{ok: (() => {{ return {script}\n}})() ?? null}} }} \
             catch (e) {{ return {{error: String(e)}} }} }})())"
        );
        let text = self.safari("js", json!(wrapped))?;
        let answer: Value = text
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .ok_or_else(|| {
                needs_setup(
                    "Safari ran no JavaScript: the host's owner turns on Develop > Allow \
                     JavaScript from Apple Events in Safari",
                )
            })?;
        match answer["error"].as_str() {
            Some(error) => Err(Failure::new(code::reader_failed, error.into())),
            None => Ok(answer["ok"].clone()),
        }
    }

    /// Bind the page's document token to the origin Safari itself reports.
    fn document(&self) -> Result<String, Failure> {
        let script = "globalThis.__latchDocument ??= Math.random().toString(36).slice(2)";
        let pair = self.safari("document", json!(script))?;
        let (Some(token), Some(url)) = (pair[0].as_str(), pair[1].as_str()) else {
            return Err(failed(
                "Safari could not identify the active document".into(),
            ));
        };
        Ok(format!("{} {token}", super::core::audited(url)))
    }

    /// Waits out the pace before an input, and counts it.
    fn act(&mut self, loads: bool) -> Result<(), Failure> {
        let wait = self.pace.next(Instant::now(), loads)?;
        std::thread::sleep(wait.min(self.by(wait).saturating_duration_since(Instant::now())));
        Ok(())
    }

    /// The element at CSS point (`x`, `y`), and the page's web area; only
    /// an element of the session's page.
    fn element_at(&self, x: f64, y: f64) -> Result<(CFType, CFType), Failure> {
        let (point, area) = self.on_screen(x, y)?;
        let mut hit: CFTypeRef = std::ptr::null();
        // SAFETY: on success `hit` is a new reference, owned by the wrapper.
        let element = unsafe {
            let app = ax_app(self.pid);
            let err = AXUIElementCopyElementAtPosition(
                app.as_CFTypeRef(),
                point.x as f32,
                point.y as f32,
                &mut hit,
            );
            (err == 0 && !hit.is_null()).then(|| CFType::wrap_under_create_rule(hit))
        }
        .ok_or_else(|| failed("Safari has nothing at that point".into()))?;
        if !in_page(&element, &area) {
            return Err(Failure::new(
                code::covered_target,
                "that point is not on the session's page in Safari".into(),
            ));
        }
        Ok((element, area))
    }

    /// CSS point (`x`, `y`) in the page as a point on the screen, and the
    /// page's web area.
    fn on_screen(&self, x: f64, y: f64) -> Result<(Point, CFType), Failure> {
        let area = find_web_area(&self.ax)
            .ok_or_else(|| failed("Safari shows no page in the session's window".into()))?;
        let (origin, size) = ax_frame(&area).ok_or_else(|| failed("no page frame".into()))?;
        let css_width = self.js("innerWidth")?.as_f64().unwrap_or(size.x);
        Ok((to_screen(origin, size.x, css_width, x, y), area))
    }
}

impl Driver for Safari {
    fn limit(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    /// The session is one tab: its window's current one.
    fn tabs(&mut self) -> Result<Vec<Tab>, Failure> {
        let page = self.safari("page", Value::Null)?;
        Ok(vec![Tab {
            tab: TAB.into(),
            url: page["url"].as_str().unwrap_or_default().into(),
            title: page["title"].as_str().unwrap_or_default().into(),
            opener: None,
            active: true,
        }])
    }

    fn new_tab(&mut self, _: Option<&str>) -> Result<String, Failure> {
        Err(one_tab())
    }

    fn switch_tab(&mut self, tab: &str) -> Result<(), Failure> {
        (tab == TAB).then_some(()).ok_or_else(one_tab)
    }

    fn front(&mut self) -> Result<(), Failure> {
        self.safari("front", Value::Null).map(drop)
    }

    fn close_tab(&mut self, _: &str) -> Result<(), Failure> {
        Err(one_tab())
    }

    fn active_tab(&self) -> String {
        TAB.into()
    }

    fn navigate(&mut self, url: &str) -> Result<(), Failure> {
        self.act(true)?;
        self.safari("navigate", json!(url))?;
        self.settle().map(drop)
    }

    fn back(&mut self) -> Result<bool, Failure> {
        if self.js("history.length")?.as_u64().unwrap_or(0) < 2 {
            return Ok(false);
        }
        self.act(true)?;
        self.js("history.back()")?;
        self.settle()?;
        Ok(true)
    }

    fn frames(&mut self) -> Result<Vec<Frame>, Failure> {
        Ok(vec![Frame {
            id: "main".into(),
            parent: None,
            document: self.document()?,
        }])
    }

    fn run(&mut self, _frame: &Frame, expression: &str) -> Result<Value, Failure> {
        self.js(&format!("(() => {{ {READER}\n }})(), {expression}"))
    }

    fn call(&mut self, _: &Frame, _: &str, _: Vec<Value>) -> Result<Value, Failure> {
        Err(Failure::new(
            code::fill_refused,
            format!(
                "Safari can't fill from the vault: latch can't keep a filled value from leaving the owner's own browser. {}",
                super::OWN_SAFARI
            ),
        ))
    }

    fn reaches(&mut self, _: &Frame, _: f64, _: f64) -> Result<bool, Failure> {
        Ok(true)
    }

    fn holds_focus(&mut self, _: &Frame) -> Result<bool, Failure> {
        Ok(true)
    }

    fn frame_offset(&mut self, _: &Frame) -> Result<(f64, f64), Failure> {
        Ok((0.0, 0.0))
    }

    fn pace_input(&mut self, keys: bool) -> Result<bool, Failure> {
        self.act(false)?;
        if keys {
            self.safari("raise", Value::Null)?;
        }
        Ok(true)
    }

    /// Presses the element at the point, focused first as a click would;
    /// only an element of the session's page.
    fn click(&mut self, x: f64, y: f64) -> Result<(), Failure> {
        let (element, _) = self.element_at(x, y)?;
        // SAFETY: `element` is a live AXUIElement.
        unsafe {
            AXUIElementSetAttributeValue(
                element.as_CFTypeRef(),
                cf("AXFocused").as_concrete_TypeRef(),
                CFBoolean::true_value().as_CFTypeRef(),
            );
        }
        let pressed = ax_press(&element);
        if pressed != 0 {
            return Err(failed(format!(
                "Safari would not press that element (AXError {pressed})"
            )));
        }
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), Failure> {
        for ch in text.chars() {
            let (key, shift) = key_of(ch).unwrap_or((0, false));
            self.key(key, if shift { SHIFT } else { 0 }, Some(ch))?;
        }
        Ok(())
    }

    fn select_all(&mut self) -> Result<(), Failure> {
        self.key(0, COMMAND, None)
    }

    fn press(&mut self, key: &str) -> Result<(), Failure> {
        let code = named_key(key).ok_or_else(|| {
            Failure::new(
                code::bad_key,
                format!("unknown key {key:?}; keys: {}", KEY_NAMES.join(", ")),
            )
        })?;
        self.key(code, 0, None)
    }

    fn wheel(&mut self, _: f64, _: f64, delta_y: f64) -> Result<(), Failure> {
        self.act(false)?;
        self.js(&format!("scrollBy(0, {delta_y})")).map(drop)
    }

    fn settle(&mut self) -> Result<Vec<Event>, Failure> {
        std::thread::sleep(Duration::from_millis(300));
        let deadline = self.by(LOADING);
        while self.js("document.readyState").ok() != Some(json!("complete"))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(Vec::new())
    }

    fn dialog_open(&self) -> bool {
        false
    }

    fn answer_dialog(&mut self, _: bool, _: Option<&str>) -> Result<(), Failure> {
        Err(Failure::new(code::no_dialog, "no dialog is open".into()))
    }

    fn eval(&mut self, _: &str) -> Result<Value, Failure> {
        unreachable!("no eval capability")
    }

    // The core refuses these before dispatch: `capabilities` has none.
    fn set_files(&mut self, _: &Frame, _: &str, _: &[PathBuf]) -> Result<(), Failure> {
        unreachable!("no upload capability")
    }

    fn upload_folder(&self) -> PathBuf {
        PathBuf::new()
    }

    fn downloads(&mut self) -> Result<Vec<Download>, Failure> {
        unreachable!("no downloads capability")
    }

    fn download_file(&mut self, _: &str) -> Result<(Download, PathBuf), Failure> {
        unreachable!("no downloads capability")
    }

    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }

    /// `do JavaScript` runs the reader in the page's own world.
    fn reader_in_page(&self) -> bool {
        true
    }

    /// The element at the point and all the text of the largest part of the
    /// page around it that shows at most `WITNESS_LINES`, as Accessibility
    /// reads them.
    fn witness(&mut self, x: f64, y: f64) -> Result<Value, Failure> {
        let (element, area) = self.element_at(x, y)?;
        let lines = std::iter::successors(Some(element.clone()), |at| ax_attribute(at, "AXParent"))
            .take_while(|at| !same(at, &area))
            .chain([area.clone()])
            .map_while(|at| ax_lines(&at, &element))
            .last()
            .ok_or_else(|| {
                failed("the element at that point shows too much text to review".into())
            })?;
        let name = ["AXTitle", "AXDescription"]
            .into_iter()
            .find_map(|name| ax_text(&element, name).filter(|text| !text.trim().is_empty()));
        let role = ax_text(&element, "AXRole").map(|role| match role.as_str() {
            "AXRadioButton" => "radio".to_string(),
            _ => role.trim_start_matches("AX").to_lowercase(),
        });
        Ok(json!({"role": role, "name": name, "lines": lines}))
    }

    /// No Screen Recording: Safari sessions have no screenshots.
    fn screenshot(&mut self) -> Result<(Value, Vec<u8>), Failure> {
        let mut failure = Failure::new(
            code::unsupported_capability,
            "this session's engine has no screenshot".into(),
        );
        failure.details = json!({"capability": "screenshot"});
        Err(failure)
    }

    /// Closes the session's window; Safari itself keeps running.
    fn close(&mut self) -> Value {
        // A pending navigation can already be waiting for Leave Page.
        // The close event itself can also produce a sheet and block on it.
        let deadline = Instant::now() + EVENT;
        let window = self.window;
        let owned = &self.ax;
        let Some(tab) = &self.original_tab else {
            return json!({"closed":self.safari("close", Value::Null).is_ok(), "forced":false});
        };
        if single_tab(owned).is_some_and(|current| !same(tab, &current)) {
            return json!({"closed":false, "forced":false});
        }
        let leave = || press_leave(owned, tab, None);
        leave();
        let closing = std::thread::spawn(move || jxa(json!(["close", window, null]), deadline));
        // The Apple Event may return before Safari presents its sheet.
        while Instant::now() < deadline {
            if closing.is_finished() && ax_text(owned, "AXRole").is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            if leave() {
                break;
            }
        }
        let closed = matches!(closing.join(), Ok(Ok(_)));
        json!({"closed": closed, "forced": false})
    }
}

impl Runtime for Safari {
    fn unanswered(&mut self) -> bool {
        false
    }
}

impl Safari {
    /// One key to Safari, only while the session's window holds its focus.
    fn key(&self, key: u16, flags: u64, text: Option<char>) -> Result<(), Failure> {
        let app = ax_app(self.pid);
        let stopped = |reason: &str| {
            Failure::new(
                code::not_focused,
                format!(
                    "latch couldn't verify focus on the session's Safari page ({reason}); keyboard input stopped"
                ),
            )
        };
        let window =
            ax_attribute(&app, "AXFocusedWindow").ok_or_else(|| stopped("no focused window"))?;
        if !same(&window, &self.ax) {
            return Err(stopped("another window has focus"));
        }
        let page = find_web_area(&self.ax).ok_or_else(|| stopped("couldn't find the page"))?;
        let focused = ax_attribute(&app, "AXFocusedUIElement")
            .ok_or_else(|| stopped("no focused element"))?;
        if !in_page(&focused, &page) {
            return Err(stopped(
                "couldn't confirm the focused element belongs to this page",
            ));
        }
        for down in [true, false] {
            // SAFETY: a new event, owned by `post`; the text is `len` UTF-16 units.
            let event = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), key, down) };
            if let Some(ch) = text {
                let mut units = [0u16; 2];
                let units = ch.encode_utf16(&mut units);
                // SAFETY: a live event and `units.len()` units.
                unsafe { CGEventKeyboardSetUnicodeString(event, units.len(), units.as_ptr()) };
            }
            // SAFETY: a live event.
            unsafe { CGEventSetFlags(event, flags) };
            post(self.pid, event);
            std::thread::sleep(PER_KEY / 2);
        }
        Ok(())
    }
}

/// Input paced like a person's, and counted.
#[derive(Default)]
struct Pace {
    last: Option<(Instant, bool)>,
    count: u32,
}

impl Pace {
    /// How long to wait before the next action (`loads`: a navigation);
    /// past `ACTIONS` none is allowed.
    fn next(&mut self, now: Instant, loads: bool) -> Result<Duration, Failure> {
        if self.count >= ACTIONS {
            return Err(Failure::new(
                code::step_budget,
                format!(
                    "a Safari session takes at most {ACTIONS} actions; close it and open another"
                ),
            ));
        }
        self.count += 1;
        let wait = self.last.map_or(Duration::ZERO, |(at, loaded)| {
            (at + if loaded { AFTER_LOAD } else { PACE }).saturating_duration_since(now)
        });
        self.last = Some((now + wait, loads));
        Ok(wait)
    }
}

const SHIFT: u64 = 0x0002_0000;
const COMMAND: u64 = 0x0010_0000;
/// The US layout by virtual key code, unshifted and shifted (`\0`: none).
const US: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0 `";
const US_SHIFTED: &str = "ASDFHGZXCV\0BQWERYT!@#$^%+(&_*)}OU{IP\0LJ\"K:|<?NM>\0 ~";

/// `ch`'s key on a US keyboard, and whether it takes shift.
fn key_of(ch: char) -> Option<(u16, bool)> {
    let at = |layout: &str| layout.chars().position(|c| c == ch && c != '\0');
    at(US)
        .map(|key| (key as u16, false))
        .or_else(|| at(US_SHIFTED).map(|key| (key as u16, true)))
        .or_else(|| (ch == '\n').then_some((36, false)))
}

/// The virtual key codes of `KEY_NAMES`, in its order.
const NAMED: [u16; 14] = [
    36, 48, 53, 51, 117, 49, 126, 125, 123, 124, 115, 119, 116, 121,
];

fn named_key(name: &str) -> Option<u16> {
    KEY_NAMES
        .iter()
        .position(|known| *known == name)
        .map(|at| NAMED[at])
}

/// A CSS point on a web area at `origin` (screen points), `width` points
/// wide and `css_width` CSS pixels wide (the page's zoom).
fn to_screen(origin: Point, width: f64, css_width: f64, x: f64, y: f64) -> Point {
    let scale = if css_width > 0.0 {
        width / css_width
    } else {
        1.0
    };
    Point {
        x: origin.x + x * scale,
        y: origin.y + y * scale,
    }
}

fn post(pid: i32, event: CFTypeRef) {
    // SAFETY: `event` is a new event, released here once posted.
    unsafe {
        let event = CFType::wrap_under_create_rule(event);
        CGEventPostToPid(pid, event.as_CFTypeRef());
    }
}

fn same(a: &CFType, b: &CFType) -> bool {
    // SAFETY: both are live CF objects.
    unsafe { CFEqual(a.as_CFTypeRef(), b.as_CFTypeRef()) != 0 }
}

fn cf(name: &'static str) -> CFString {
    CFString::from_static_string(name)
}

fn trusted() -> bool {
    // SAFETY: a constant the framework defines.
    let key = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
    // SAFETY: a valid dictionary.
    unsafe { AXIsProcessTrustedWithOptions(options.as_CFTypeRef()) != 0 }
}

fn ax_app(pid: i32) -> CFType {
    // SAFETY: a new reference, owned by the wrapper.
    unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) }
}

fn ax_attribute(element: &CFType, name: &'static str) -> Option<CFType> {
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: on success `value` is a new reference, owned by the wrapper.
    unsafe {
        let err = AXUIElementCopyAttributeValue(
            element.as_CFTypeRef(),
            cf(name).as_concrete_TypeRef(),
            &mut value,
        );
        (err == 0 && !value.is_null()).then(|| CFType::wrap_under_create_rule(value))
    }
}

fn ax_children(element: &CFType, name: &'static str) -> Vec<CFType> {
    ax_attribute(element, name)
        .and_then(|value| value.downcast::<core_foundation::array::CFArray>())
        .map(|items| {
            // SAFETY: each item is an AXUIElement the array keeps alive.
            items
                .iter()
                .map(|item| unsafe { CFType::wrap_under_get_rule(*item) })
                .collect()
        })
        .unwrap_or_default()
}

/// An element's position and size, in screen points.
fn ax_frame(element: &CFType) -> Option<(Point, Point)> {
    let read = |name, kind| {
        let value = ax_attribute(element, name)?;
        let mut point = Point::default();
        // SAFETY: a CGPoint (1) or CGSize (2) AXValue, read into two f64s.
        let ok = unsafe { AXValueGetValue(value.as_CFTypeRef(), kind, (&raw mut point).cast()) };
        (ok != 0).then_some(point)
    };
    Some((read("AXPosition", 1)?, read("AXSize", 2)?))
}

fn ax_text(element: &CFType, name: &'static str) -> Option<String> {
    ax_attribute(element, name)
        .and_then(|value| value.downcast::<CFString>())
        .map(|text| text.to_string())
}

/// The text `element` shows, in reading order, one line per static text
/// or image description, never what a field holds, with `TARGET` where
/// `target` is; `None` when it shows more than `WITNESS_LINES` or holds
/// more than `WITNESS_NODES` elements.
fn ax_lines(element: &CFType, target: &CFType) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut shown_lines = 0;
    let mut stack = vec![element.clone()];
    for _ in 0..WITNESS_NODES {
        let Some(at) = stack.pop() else {
            return Some(lines);
        };
        let role = ax_text(&at, "AXRole").unwrap_or_default();
        if same(&at, target) {
            lines.push(TARGET.into());
        }
        if FIELDS.contains(&role.as_str()) {
            continue;
        }
        let shown = match role.as_str() {
            "AXStaticText" => ax_text(&at, "AXValue"),
            "AXImage" => ax_text(&at, "AXDescription"),
            _ => None,
        };
        if let Some(text) = shown
            && !text.trim().is_empty()
        {
            lines.push(text.trim().to_string());
            shown_lines += 1;
            if shown_lines > WITNESS_LINES {
                return None;
            }
        }
        stack.extend(ax_children(&at, "AXChildren").into_iter().rev());
    }
    stack.is_empty().then_some(lines)
}

/// Whether `element` is a page, or `None` when its role can't be read.
fn web_area(element: &CFType) -> Option<bool> {
    ax_text(element, "AXRole").map(|role| role == "AXWebArea")
}

/// Whether native input at `element` reaches the session's `page` and no
/// frame's: the page can steer input only within its own document.
fn in_page(element: &CFType, page: &CFType) -> bool {
    let up = std::iter::successors(Some(element.clone()), |at| ax_attribute(at, "AXParent"));
    nearest_page_is_session(up.map(|at| (web_area(&at), same(&at, page))))
}

/// Walking up from an element, each step a page (`None`: unknown) and
/// whether it is the session's: the nearest page must be the session's.
fn nearest_page_is_session(mut up: impl Iterator<Item = (Option<bool>, bool)>) -> bool {
    up.find(|&(web_area, _)| web_area != Some(false))
        .is_some_and(|(web_area, session)| web_area == Some(true) && session)
}

/// The window's page: its first `AXWebArea`, breadth first (it is shallow).
fn find_web_area(window: &CFType) -> Option<CFType> {
    let mut queue = std::collections::VecDeque::from([window.clone()]);
    while let Some(element) = queue.pop_front() {
        if web_area(&element) == Some(true) {
            return Some(element);
        }
        queue.extend(ax_children(&element, "AXChildren"));
    }
    None
}

/// The host finds the worker's blank window before navigation. Keep the
/// native handles on the same thread even if the worker exits.
pub(super) async fn track(
    recovery: &super::leave::Recovery,
    ready: &Value,
) -> Option<tokio::sync::oneshot::Sender<()>> {
    let pid = i32::try_from(ready["pid"].as_i64()?).ok()?;
    let marker = ready["marker"].as_str()?.to_owned();
    recovery
        .track(
            move || {
                let windows = ax_children(&ax_app(pid), "AXWindows");
                let mut matches = windows.into_iter().filter(|w| marked(w, &marker));
                let window = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                let tab = single_tab(&window)?;
                Some((window, tab))
            },
            |(window, tab)| {
                let sheet = native_sheet(window)?;
                same(tab, &single_tab(window)?).then_some(sheet)
            },
            |(window, tab), sheet| {
                press_leave(window, tab, Some(sheet));
            },
        )
        .await
}

/// The tab bar must expose a single native tab. Never infer tab identity
/// from page text, position, or the fact that the window is still ours.
fn single_tab(window: &CFType) -> Option<CFType> {
    let mut queue = std::collections::VecDeque::from([window.clone()]);
    for _ in 0..128 {
        let item = queue.pop_front()?;
        match ax_text(&item, "AXRole")?.as_str() {
            "AXWebArea" | "AXSheet" => continue,
            "AXTabGroup" => {
                let [tab] = <[CFType; 1]>::try_from(ax_children(&item, "AXTabs")).ok()?;
                return Some(tab);
            }
            _ => queue.extend(ax_children(&item, "AXChildren")),
        }
    }
    None
}

fn marked(window: &CFType, marker: &str) -> bool {
    ax_text(window, "AXTitle").is_some_and(|title| title.contains(marker))
}

fn native_sheet(window: &CFType) -> Option<CFType> {
    ax_children(window, "AXChildren")
        .into_iter()
        .find(|item| ax_text(item, "AXRole").as_deref() == Some("AXSheet"))
}

/// Never search a web area, use the focused window or post a keystroke.
fn press_leave(window: &CFType, tab: &CFType, previous: Option<&CFType>) -> bool {
    let Some(sheet) = native_sheet(window) else {
        return false;
    };
    if previous.is_some_and(|old| !same(old, &sheet)) {
        return false;
    }
    let children = ax_children(&sheet, "AXChildren");
    let mut buttons = Vec::new();
    let mut title = None;
    for child in &children {
        match ax_text(child, "AXRole").as_deref() {
            Some("AXButton") => {
                buttons.push((ax_text(child, "AXTitle").unwrap_or_default(), child));
            }
            Some("AXStaticText") if title.is_none() => title = ax_text(child, "AXValue"),
            _ => {}
        }
    }
    let Some(button) = super::leave::leave_button(title.as_deref().unwrap_or_default(), &buttons)
    else {
        return false;
    };
    single_tab(window).is_some_and(|current| same(tab, &current)) && ax_press(button) == 0
}

fn ax_press(element: &CFType) -> i32 {
    // SAFETY: the caller retains the AX element through this call.
    unsafe { AXUIElementPerformAction(element.as_CFTypeRef(), cf("AXPress").as_concrete_TypeRef()) }
}

fn safari_pid() -> Option<i32> {
    let out = Command::new("/usr/bin/pgrep")
        .args(["-nx", "Safari"])
        .output();
    let pid = String::from_utf8(out.ok()?.stdout).ok()?;
    pid.trim().parse().ok()
}

/// One `JXA` operation, by `deadline`.
fn jxa(args: Value, deadline: Instant) -> Result<Value, Failure> {
    let mut child = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| failed(format!("osascript: {err}")))?;
    let pid = child.id() as libc::pid_t;
    child
        .stdin
        .take()
        .expect("piped")
        // The request goes in on stdin, never in argv, where other local
        // processes could read a typed password or code.
        .write_all(format!("const REQUEST = {args};\n{JXA}").as_bytes())
        .map_err(|err| failed(err.to_string()))?;
    // Read while it runs: a page's answer can be larger than a pipe holds.
    let (sent, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || sent.send(child.wait_with_output()));
    let wait = deadline.saturating_duration_since(Instant::now());
    let Ok(output) = done.recv_timeout(wait) else {
        // SAFETY: a signal to our own child, which is reaped by its thread.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        return Err(Failure::new(
            code::engine_error,
            "Safari did not answer in time; a dialog on the page may be waiting for the owner"
                .into(),
        ));
    };
    let output = output.map_err(|err| failed(format!("osascript: {err}")))?;
    let err = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(failed(format!("Safari: {}", err.trim())));
    }
    serde_json::from_slice(&output.stdout).map_err(|err| failed(format!("Safari's answer: {err}")))
}

fn needs_setup(message: &str) -> Failure {
    Failure::new(code::needs_setup, message.into())
}

const TAB: &str = "t1";

fn one_tab() -> Failure {
    Failure::new(
        code::unsupported_capability,
        "a Safari session is one tab".into(),
    )
}

fn failed(message: String) -> Failure {
    Failure::new(code::engine_failed, message)
}

/// Whether the login session's screen is locked.
fn screen_locked() -> bool {
    // SAFETY: a copy we own, or null outside a login session.
    let session = unsafe { CGSessionCopyCurrentDictionary() };
    if session.is_null() {
        return false;
    }
    // SAFETY: a CFDictionary, released when dropped.
    locked(&unsafe { CFDictionary::wrap_under_create_rule(session as _) })
}

/// Whether a login session's description says its screen is locked.
fn locked(session: &CFDictionary<CFString, CFType>) -> bool {
    session
        .find(CFString::from_static_string("CGSSessionScreenIsLocked"))
        .and_then(|locked| locked.downcast::<CFBoolean>())
        .is_some_and(bool::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_are_paced_like_a_persons_and_capped_per_session() {
        let mut pace = Pace::default();
        let start = Instant::now();
        assert_eq!(pace.next(start, true).unwrap(), Duration::ZERO);
        assert_eq!(pace.next(start, false).unwrap(), AFTER_LOAD);
        let half = Duration::from_millis(500);
        assert_eq!(
            pace.next(start + AFTER_LOAD + half, false).unwrap(),
            PACE - half
        );
        for _ in 3..ACTIONS {
            pace.next(start + Duration::from_secs(3600), false).unwrap();
        }
        assert_eq!(pace.next(start, false).unwrap_err().code, "step_budget");
    }

    #[test]
    fn characters_and_named_keys_map_to_us_key_codes() {
        let shifted = |key| Some((key, true));
        let cases = [
            ('a', Some((0, false))),
            ('A', shifted(0)),
            ('1', Some((18, false))),
        ];
        let cases = cases
            .into_iter()
            .chain([('!', shifted(18)), ('@', shifted(19)), ('é', None)]);
        for (ch, key) in cases {
            assert_eq!(key_of(ch), key, "{ch:?}");
        }
        assert_eq!(named_key("Enter"), Some(36));
        assert_eq!(named_key("PageDown"), Some(121));
    }

    #[test]
    fn input_reaches_only_the_sessions_own_page() {
        let (node, page, session) = (
            (Some(false), false),
            (Some(true), false),
            (Some(true), true),
        );
        let cases = [
            (vec![node, session], true),
            (vec![session], true),
            (vec![node, page, node, session], false),
            (vec![node, (None, false), session], false),
            (vec![node, node], false),
        ];
        for (up, reaches) in cases {
            assert_eq!(
                nearest_page_is_session(up.clone().into_iter()),
                reaches,
                "{up:?}"
            );
        }
    }

    #[test]
    fn css_points_scale_onto_the_screen_with_the_pages_zoom() {
        let origin = Point { x: 100.0, y: 200.0 };
        let at = |css_width| to_screen(origin, 800.0, css_width, 10.0, 20.0);
        assert_eq!(at(800.0), Point { x: 110.0, y: 220.0 });
        assert_eq!(at(400.0), Point { x: 120.0, y: 240.0 });
    }

    #[test]
    fn a_locked_session_is_told_apart() {
        let pair = |value: bool| {
            CFDictionary::from_CFType_pairs(&[(
                CFString::from_static_string("CGSSessionScreenIsLocked"),
                CFBoolean::from(value).as_CFType(),
            )])
        };
        assert!(locked(&pair(true)));
        assert!(!locked(&pair(false)));
        assert!(!locked(
            &CFDictionary::<CFString, CFType>::from_CFType_pairs(&[])
        ));
    }
}
