//! The Safari driver: the owner's own signed-in Safari, in a window of the
//! session's own; latch touches no other window and never quits Safari.
//! Tabs, navigation and reading go through Apple Events (`JXA`) and `do
//! JavaScript` in the page's own world, main frame only (Safari has no
//! isolated world). A click presses the accessibility element at the point
//! (or, if it takes no press, posts a mouse click), and keys and the wheel
//! are events posted to Safari alone, so Safari stays in the background.
//! Input is paced like a person's (`PACE`, `AFTER_LOAD`, `ACTIONS`). There
//! are no screenshots, uploads or downloads, and vault fill is refused.
//! macOS asks the owner once for Accessibility and for Automation of
//! Safari; Safari must allow JavaScript from Apple Events.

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
/// How long one Apple Event may take; a page dialog blocks `do JavaScript`.
const EVENT: Duration = Duration::from_secs(10);
const LOADING: Duration = Duration::from_secs(20);

/// Safari's side, one operation per run: `[op, window, tab, arg]` in, JSON out.
const JXA: &str = r#"
function run(argv) {
  const [op, w, i, arg] = JSON.parse(argv[0]);
  const s = Application('Safari');
  if (op === 'open') {
    s.Document().make();
    const win = s.windows[0];
    win.currentTab.url = arg;
    return JSON.stringify(win.id());
  }
  const win = s.windows.byId(w);
  const tab = () => win.tabs[i];
  let out = null;
  switch (op) {
    case 'tabs':
      out = {current: win.currentTab.index() - 1, bounds: win.bounds(),
             tabs: win.tabs().map(t => ({url: t.url() || '', title: t.name() || ''}))};
      break;
    case 'new_tab': { const t = s.Tab({url: arg}); win.tabs.push(t); win.currentTab = t; break; }
    case 'switch': win.currentTab = tab(); break;
    case 'close_tab': tab().close(); break;
    case 'navigate': tab().url = arg; break;
    case 'js': out = s.doJavaScript(arg, {in: tab()}); break;
    case 'raise': win.index = 1; break;
    case 'front': win.index = 1; win.currentTab = tab(); s.activate(); break;
    case 'close': win.close(); break;
  }
  return JSON.stringify(out === undefined ? null : out);
}
"#;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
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
    fn CGEventCreateMouseEvent(s: *const c_void, kind: u32, at: Point, b: u32) -> CFTypeRef;
    fn CGEventCreateScrollWheelEvent2(
        s: *const c_void,
        u: u32,
        n: u32,
        y: i32,
        x: i32,
        z: i32,
    ) -> CFTypeRef;
    fn CGEventSetLocation(event: CFTypeRef, at: Point);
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
    pid: i32,
    window: i64,
    /// The session's ids for its window's tabs, in the window's order.
    tabs: Vec<String>,
    active: usize,
    next_tab: u32,
    events: Vec<Event>,
    deadline: Option<Instant>,
    pace: Pace,
}

impl Safari {
    /// A window of the session's own in the owner's Safari, started in the
    /// background if it isn't running, on a blank page.
    pub fn launch() -> Result<Self, Failure> {
        if !trusted() {
            return Err(needs_setup(
                "Plow Latch needs Accessibility to type and click in Safari: the host's owner \
                 switches it on in System Settings > Privacy & Security > Accessibility",
            ));
        }
        // An Apple Event starts Safari if it isn't running, without showing it.
        let window = jxa(json!(["open", 0, 0, "about:blank"]), Instant::now() + EVENT)?
            .as_i64()
            .ok_or_else(|| failed("Safari opened no window".into()))?;
        let pid = safari_pid().ok_or_else(|| failed("Safari is not running".into()))?;
        Ok(Safari {
            pid,
            window,
            tabs: vec!["t1".into()],
            active: 0,
            next_tab: 2,
            events: Vec::new(),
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

    fn safari(&self, op: &str, tab: usize, arg: Value) -> Result<Value, Failure> {
        jxa(json!([op, self.window, tab, arg]), self.by(EVENT))
    }

    /// Runs `script` in the active tab's page and answers its JSON value.
    fn js(&self, script: &str) -> Result<Value, Failure> {
        let wrapped = format!(
            "JSON.stringify((() => {{ try {{ return {{ok: (() => {{ return {script}\n}})() ?? null}} }} \
             catch (e) {{ return {{error: String(e)}} }} }})())"
        );
        let text = self.safari("js", self.active, json!(wrapped))?;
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

    /// The window's tabs, matched to the session's ids: tabs the page opened
    /// get new ids (and a `NewTab` event), tabs that went lose theirs.
    fn listed(&mut self) -> Result<(Vec<Value>, Value), Failure> {
        let listed = self.safari("tabs", 0, Value::Null)?;
        let tabs = listed["tabs"].as_array().cloned().unwrap_or_default();
        while self.tabs.len() < tabs.len() {
            let id = format!("t{}", self.next_tab);
            self.next_tab += 1;
            let at = self.tabs.len();
            self.events.push(Event::NewTab {
                tab: id.clone(),
                url: tabs[at]["url"].as_str().unwrap_or_default().into(),
                opener: Some(self.tabs[self.active].clone()),
            });
            self.tabs.push(id);
        }
        for gone in self.tabs.split_off(tabs.len()) {
            self.events.push(Event::TabClosed { tab: gone });
        }
        self.active = listed["current"].as_u64().unwrap_or(0) as usize;
        Ok((tabs, listed["bounds"].clone()))
    }

    fn index(&self, tab: &str) -> Result<usize, Failure> {
        self.tabs
            .iter()
            .position(|id| id == tab)
            .ok_or_else(|| Failure::new(code::no_such_tab, format!("no tab {tab} in this session")))
    }

    /// Waits out the pace before an input, and counts it.
    fn act(&mut self, loads: bool) -> Result<(), Failure> {
        let wait = self.pace.next(Instant::now(), loads)?;
        std::thread::sleep(wait.min(self.by(wait).saturating_duration_since(Instant::now())));
        Ok(())
    }

    /// The session's window ahead of the owner's in Safari, so its keys go there.
    fn raise(&self) -> Result<(), Failure> {
        self.safari("raise", self.active, Value::Null).map(drop)
    }

    /// CSS point (`x`, `y`) in the active tab as a point on the screen, and
    /// the session's window as accessibility sees it.
    fn on_screen(&mut self, x: f64, y: f64) -> Result<(Point, CFType), Failure> {
        let (_, bounds) = self.listed()?;
        let app = ax_app(self.pid);
        let window = ax_children(&app, "AXWindows")
            .into_iter()
            .find(|window| ax_frame(window).is_some_and(|frame| same_bounds(frame, &bounds)))
            .ok_or_else(|| failed("the session's Safari window is gone".into()))?;
        let area = find_web_area(&window)
            .ok_or_else(|| failed("Safari shows no page in the session's window".into()))?;
        let (origin, size) = ax_frame(&area).ok_or_else(|| failed("no page frame".into()))?;
        let css_width = self.js("innerWidth")?.as_f64().unwrap_or(size.x);
        Ok((to_screen(origin, size.x, css_width, x, y), window))
    }
}

impl Driver for Safari {
    fn limit(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    fn tabs(&mut self) -> Result<Vec<Tab>, Failure> {
        let (tabs, _) = self.listed()?;
        Ok(tabs
            .iter()
            .zip(&self.tabs)
            .enumerate()
            .map(|(at, (tab, id))| Tab {
                tab: id.clone(),
                url: tab["url"].as_str().unwrap_or_default().into(),
                title: tab["title"].as_str().unwrap_or_default().into(),
                opener: None,
                active: at == self.active,
            })
            .collect())
    }

    fn new_tab(&mut self, url: Option<&str>) -> Result<String, Failure> {
        self.act(url.is_some())?;
        self.listed()?;
        self.safari("new_tab", 0, json!(url.unwrap_or("about:blank")))?;
        let id = format!("t{}", self.next_tab);
        self.next_tab += 1;
        self.tabs.push(id.clone());
        self.active = self.tabs.len() - 1;
        Ok(id)
    }

    fn switch_tab(&mut self, tab: &str) -> Result<(), Failure> {
        let at = self.index(tab)?;
        self.safari("switch", at, Value::Null)?;
        self.active = at;
        Ok(())
    }

    fn front(&mut self) -> Result<(), Failure> {
        self.safari("front", self.active, Value::Null).map(drop)
    }

    fn close_tab(&mut self, tab: &str) -> Result<(), Failure> {
        let at = self.index(tab)?;
        self.safari("close_tab", at, Value::Null)?;
        self.tabs.remove(at);
        self.listed().map(drop)
    }

    fn active_tab(&self) -> String {
        self.tabs[self.active].clone()
    }

    fn navigate(&mut self, url: &str) -> Result<(), Failure> {
        self.act(true)?;
        self.safari("navigate", self.active, json!(url))?;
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
        let document =
            self.js("globalThis.__latchDocument ??= Math.random().toString(36).slice(2)")?;
        Ok(vec![Frame {
            id: "main".into(),
            parent: None,
            document: document.as_str().unwrap_or_default().into(),
        }])
    }

    fn run(&mut self, _frame: &Frame, expression: &str) -> Result<Value, Failure> {
        self.js(&format!("(() => {{ {READER}\n }})(), {expression}"))
    }

    fn call(&mut self, _: &Frame, _: &str, _: Vec<Value>) -> Result<Value, Failure> {
        Err(Failure::new(
            code::fill_refused,
            "Safari can't fill from the vault: latch can't keep a filled value from leaving \
             the owner's own browser. Ask the owner to sign in, or use another engine"
                .into(),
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

    /// Presses the element at the point, focused first as a click would.
    /// One that takes no press gets a mouse click posted to Safari.
    fn click(&mut self, x: f64, y: f64) -> Result<(), Failure> {
        self.act(false)?;
        let (point, window) = self.on_screen(x, y)?;
        let app = ax_app(self.pid);
        let mut hit: CFTypeRef = std::ptr::null();
        // SAFETY: on success `hit` is a new reference, owned by the wrapper.
        let element = unsafe {
            let err = AXUIElementCopyElementAtPosition(
                app.as_CFTypeRef(),
                point.x as f32,
                point.y as f32,
                &mut hit,
            );
            (err == 0 && !hit.is_null()).then(|| CFType::wrap_under_create_rule(hit))
        }
        .ok_or_else(|| failed("Safari has nothing at that point".into()))?;
        let mine = ax_attribute(&element, "AXWindow")
            // SAFETY: both are live CF objects.
            .is_some_and(|of| unsafe { CFEqual(of.as_CFTypeRef(), window.as_CFTypeRef()) } != 0);
        if !mine {
            return Err(Failure::new(
                code::covered_target,
                "another Safari window covers the session's at that point".into(),
            ));
        }
        // SAFETY: `element` is a live AXUIElement.
        let pressed = unsafe {
            AXUIElementSetAttributeValue(
                element.as_CFTypeRef(),
                cf("AXFocused").as_concrete_TypeRef(),
                CFBoolean::true_value().as_CFTypeRef(),
            );
            AXUIElementPerformAction(element.as_CFTypeRef(), cf("AXPress").as_concrete_TypeRef())
        };
        if pressed != 0 {
            // Left mouse down (1) and up (2).
            for kind in [1, 2] {
                // SAFETY: a new event, owned by the wrapper.
                post(self.pid, unsafe {
                    CGEventCreateMouseEvent(std::ptr::null(), kind, point, 0)
                });
            }
        }
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<(), Failure> {
        self.act(false)?;
        self.raise()?;
        for ch in text.chars() {
            let (key, shift) = key_of(ch).unwrap_or((0, false));
            self.key(key, if shift { SHIFT } else { 0 }, Some(ch))?;
        }
        Ok(())
    }

    fn select_all(&mut self) -> Result<(), Failure> {
        self.raise()?;
        self.key(0, COMMAND, None)
    }

    fn press(&mut self, key: &str) -> Result<(), Failure> {
        let code = named_key(key).ok_or_else(|| {
            Failure::new(
                code::bad_key,
                format!("unknown key {key:?}; keys: {}", KEY_NAMES.join(", ")),
            )
        })?;
        self.act(false)?;
        self.raise()?;
        self.key(code, 0, None)
    }

    fn wheel(&mut self, x: f64, y: f64, delta_y: f64) -> Result<(), Failure> {
        self.act(false)?;
        self.raise()?;
        let (point, _) = self.on_screen(x, y)?;
        // SAFETY: a new event (pixel units, one axis), owned by `post`.
        let event = unsafe {
            CGEventCreateScrollWheelEvent2(std::ptr::null(), 0, 1, -delta_y.round() as i32, 0, 0)
        };
        // SAFETY: a live event.
        unsafe { CGEventSetLocation(event, point) };
        post(self.pid, event);
        Ok(())
    }

    fn settle(&mut self) -> Result<Vec<Event>, Failure> {
        std::thread::sleep(Duration::from_millis(300));
        let deadline = self.by(LOADING);
        while self.js("document.readyState").ok() != Some(json!("complete"))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(250));
        }
        self.listed()?;
        Ok(std::mem::take(&mut self.events))
    }

    fn dialog_open(&self) -> bool {
        false
    }

    fn answer_dialog(&mut self, _: bool, _: Option<&str>) -> Result<(), Failure> {
        Err(Failure::new(code::no_dialog, "no dialog is open".into()))
    }

    /// The agent's script, its promise awaited by polling the page.
    fn eval(&mut self, script: &str) -> Result<Value, Failure> {
        let script = serde_json::to_string(script).expect("a string");
        self.js(&format!(
            "(globalThis.__latchEval = null, Promise.resolve().then(() => (0, eval)({script})).then(\
             v => __latchEval = {{ok: v ?? null}}, e => __latchEval = {{error: String(e)}}), null)"
        ))?;
        let deadline = self.by(LOADING);
        loop {
            let done = self.js("globalThis.__latchEval")?;
            if let Some(error) = done["error"].as_str() {
                return Err(Failure::new(code::eval_failed, error.into()));
            }
            if !done.is_null() {
                return Ok(done["ok"].clone());
            }
            if Instant::now() >= deadline {
                return Err(Failure::new(
                    code::eval_failed,
                    "the script did not finish".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    // The core refuses these before dispatch: `capabilities` has neither.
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
        vec!["eval".into()]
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
        let closed = self.safari("close", 0, Value::Null).is_ok();
        json!({"closed": closed, "forced": false})
    }
}

impl Runtime for Safari {
    fn unanswered(&mut self) -> bool {
        false
    }
}

impl Safari {
    fn key(&self, key: u16, flags: u64, text: Option<char>) -> Result<(), Failure> {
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

/// Whether an accessibility frame is the window bounds Safari reports.
fn same_bounds((origin, size): (Point, Point), bounds: &Value) -> bool {
    let near = |a: f64, key: &str| bounds[key].as_f64().is_some_and(|b| (a - b).abs() < 1.0);
    near(origin.x, "x") && near(origin.y, "y") && near(size.x, "width") && near(size.y, "height")
}

fn post(pid: i32, event: CFTypeRef) {
    // SAFETY: `event` is a new event, released here once posted.
    unsafe {
        let event = CFType::wrap_under_create_rule(event);
        CGEventPostToPid(pid, event.as_CFTypeRef());
    }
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

/// The window's page: its first `AXWebArea`, breadth first.
fn find_web_area(window: &CFType) -> Option<CFType> {
    let mut queue = std::collections::VecDeque::from([window.clone()]);
    let mut searched = 0;
    while let Some(element) = queue.pop_front() {
        searched += 1;
        if searched > 2_000 {
            return None;
        }
        let role = ax_attribute(&element, "AXRole").and_then(|role| role.downcast::<CFString>());
        if role.is_some_and(|role| role == "AXWebArea") {
            return Some(element);
        }
        queue.extend(ax_children(&element, "AXChildren"));
    }
    None
}

fn safari_pid() -> Option<i32> {
    let out = Command::new("/usr/bin/pgrep")
        .args(["-x", "Safari"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .parse()
        .ok()
}

/// One `JXA` operation, by `deadline`.
fn jxa(args: Value, deadline: Instant) -> Result<Value, Failure> {
    let mut child = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-"])
        .arg(args.to_string())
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
        .write_all(JXA.as_bytes())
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
        // -1743: the owner hasn't let Plow Latch control Safari.
        if err.contains("-1743") {
            return Err(needs_setup(
                "Plow Latch may not control Safari: the host's owner allows it in System \
                 Settings > Privacy & Security > Automation",
            ));
        }
        return Err(failed(format!("Safari: {}", err.trim())));
    }
    serde_json::from_slice(&output.stdout).map_err(|err| failed(format!("Safari's answer: {err}")))
}

fn needs_setup(message: &str) -> Failure {
    Failure::new(code::needs_setup, message.into())
}

fn failed(message: String) -> Failure {
    Failure::new(code::engine_failed, message)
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
        let cases = [
            ('a', 0, false),
            ('A', 0, true),
            ('1', 18, false),
            ('!', 18, true),
        ];
        let cases = cases.map(|(ch, key, shift)| (ch, Some((key, shift))));
        let cases = cases.into_iter().chain([
            ('@', Some((19, true))),
            ('\n', Some((36, false))),
            ('é', None),
        ]);
        for (ch, key) in cases {
            assert_eq!(key_of(ch), key, "{ch:?}");
        }
        assert_eq!(named_key("Enter"), Some(36));
        assert_eq!(named_key("PageDown"), Some(121));
    }

    #[test]
    fn css_points_scale_onto_the_screen_with_the_pages_zoom() {
        let origin = Point { x: 100.0, y: 200.0 };
        let at = |css_width| to_screen(origin, 800.0, css_width, 10.0, 20.0);
        assert_eq!(at(800.0), Point { x: 110.0, y: 220.0 });
        assert_eq!(at(400.0), Point { x: 120.0, y: 240.0 });
        let bounds = json!({"x": 100, "y": 200, "width": 800, "height": 600});
        let size = |width| Point { x: width, y: 600.0 };
        assert!(same_bounds((origin, size(800.0)), &bounds));
        assert!(!same_bounds((origin, size(801.5)), &bounds));
    }
}
