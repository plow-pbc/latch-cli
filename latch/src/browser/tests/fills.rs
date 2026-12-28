//! Vault fills on the pinned engine, through the host's own fill path, on
//! the test site's login, checkout, address and code pages.
//!
//! The pages are local (`http://127.0.0.1`), and the site rules refuse
//! local HTTP; the host's test-only origin map reads each local origin as
//! the HTTPS site it stands in for (`login.shop.example`, a subdomain of
//! the login's site, and a lookalike, `shop.example.evil.example`), so
//! the real rules decide. A sandboxed frame stays opaque.

use crate::failure::code;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{CALLER, HIDDEN, exec, latch, test_state, test_state_alone};
use crate::browser::engine::named;
use crate::browser::host::{self, Browsers};
use crate::vault::host::Vault;
use crate::vault::item::{CARD, IDENTITY, Item, LOGIN, Raw};
use crate::vault::store::Backend;
use crate::vault::totp::Params;

const PASSWORD: &str = "made-up-pass-7c41";
const NUMBER: &str = "4242424242424242";
/// An Amex test number: 15 digits, which providers show as 4-6-5.
const AMEX: &str = "378282246310005";
const CVV: &str = "8640";
const KEY: &str = "JBSWY3DPEHPK3PXP";
const SSN: &str = "078-05-1120";

mod cards;
mod identities;

conformance!(
    a_fill_that_cannot_finish_shows_no_value_and_keeps_the_agent_out,
    observe_lists_items_by_the_frames_that_hold_fields,
    a_login_goes_on_to_its_password_stage_in_one_pause,
    a_login_pressed_on_a_button_that_only_typing_shows_fills_and_submits,
    observe_suggests_from_hints_and_the_checks_refuse_contradictions,
    a_fill_pauses_its_own_session_and_no_other,
    a_login_after_an_edit_fills_the_new_password,
    a_sign_in_the_site_refuses_says_so,
    a_sign_in_that_bounces_says_what_the_page_shows,
    a_login_whose_page_replaces_its_email_field_still_fills_whole,
    a_login_is_typed_with_the_engines_own_keys,
    no_long_part_of_a_typed_secret_goes_into_an_address,
    a_field_that_formats_its_value_still_holds_it,
    a_code_in_one_character_boxes_fills_every_box,
    only_a_layer_of_its_own_covers_a_field_and_the_refusal_names_it,
    no_secret_goes_into_a_form_sent_by_get,
    requests_go_on_while_a_guard_outlives_its_call,
    no_vault_value_goes_into_an_editable_region,
    a_stored_password_with_a_line_break_fills_a_single_line_field,
    a_login_an_agent_asked_for_by_phone_link_fills_on_its_site,
    a_login_field_that_drops_characters_does_not_hold_the_login,
    ;
    mac:
    vault_fills_go_only_where_the_item_allows_and_never_show_a_value,
    a_filled_value_is_guarded_in_every_tab_and_blank_in_screenshots,
    a_list_of_us_states_takes_a_state_by_name_or_code,
);

/// `value` as an agent or the audit saw it, for the leak checks, less what
/// holds digits by chance and is no value: a screenshot's size and digest,
/// the id of each confirmation it carries, wherever it is quoted, and the
/// test site's ports.
fn seen(value: &Value) -> String {
    let mut value = value.clone();
    let mut ids = Vec::new();
    confirmation_ids(&value, &mut ids);
    without_incidentals(&mut value, &ids);
    value.to_string()
}

/// The ids of the confirmations `value` carries: a `confirmation`'s `id`,
/// and a `confirmation` or `confirm` given as an id.
fn confirmation_ids(value: &Value, ids: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                let id = match (key.as_str(), item) {
                    ("confirmation", Value::Object(confirmation)) => confirmation["id"].as_str(),
                    ("confirmation" | "confirm", Value::String(id)) => Some(id.as_str()),
                    _ => None,
                };
                ids.extend(id.map(str::to_string));
                confirmation_ids(item, ids);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| confirmation_ids(item, ids)),
        _ => {}
    }
}

fn without_incidentals(value: &mut Value, ids: &[String]) {
    match value {
        Value::Object(map) => {
            if let Some(shot) = map.get_mut("screenshot").and_then(Value::as_object_mut) {
                shot.remove("size");
                shot.remove("sha256");
            }
            map.values_mut()
                .for_each(|item| without_incidentals(item, ids));
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| without_incidentals(item, ids)),
        Value::String(text) => {
            *text = ids
                .iter()
                .fold(without_port(text), |text, id| text.replace(id.as_str(), ""));
        }
        _ => {}
    }
}

/// `text` with the port after the test site's host left out, and a test
/// site's own port where the payment page's address names it
/// (`?frame=PORT`); any other `?frame=` value stays.
fn without_port(text: &str) -> String {
    let text = ["127.0.0.1:", "localhost:"]
        .iter()
        .fold(text.to_string(), |text, host| {
            let mut parts = text.split(host);
            let mut out = parts.next().unwrap_or_default().to_string();
            for part in parts {
                out.push_str(host);
                out.push_str(part.trim_start_matches(|ch: char| ch.is_ascii_digit()));
            }
            out
        });
    let ports = SITE_PORTS.lock().unwrap();
    let mut parts = text.split("?frame=");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        out.push_str("?frame=");
        let digits = part.len()
            - part
                .trim_start_matches(|ch: char| ch.is_ascii_digit())
                .len();
        let ours = part[..digits]
            .parse()
            .is_ok_and(|port: u16| ports.contains(&port));
        out.push_str(if ours { &part[digits..] } else { part });
    }
    out
}

/// The ports of the test sites [`site`] started.
static SITE_PORTS: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());

/// Each time a test page reached `/beacon`, the test site's port, and
/// whether a value of four characters or more, as long as latch guards a
/// part of a secret, came along in the address (`leak=`).
static BEACONS: std::sync::Mutex<Vec<(u16, bool)>> = std::sync::Mutex::new(Vec::new());

/// How many times a page of the test site on `port` reached `/beacon`,
/// and how many of those carried a value four characters long or more.
fn beacons(port: u16) -> (usize, usize) {
    let hits = BEACONS.lock().unwrap();
    let mine = hits.iter().filter(|(p, _)| *p == port);
    (mine.clone().count(), mine.filter(|(_, leak)| *leak).count())
}

/// A failure as shown, for the leak checks (`seen`): its message is left
/// without the ids of the confirmations its details carry.
fn seen_failure(failure: &crate::failure::Failure) -> String {
    let shown = json!({"message": failure.message, "details": failure.details});
    format!("{} {}", failure.code, seen(&shown))
}

#[test]
fn the_leak_check_leaves_out_incidental_digits_and_nothing_else() {
    let shown = seen(&json!({
        "origin": "http://127.0.0.1:58640",
        "confirmation": "c8640a1b2c3d4",
        "details": {"confirmation": {
            "id": "c8640a1b2c3d4",
            "screenshot": {"sha256": "ab8640", "shot": "final", "size": 28640},
        }},
        "lines": ["Total $100.00", "cvv8640"],
        "url": "http://localhost:58640/a?c=8640",
    }));
    // The size, digest, confirmation id and port are gone; the two values
    // in the page's text and its query are still there.
    assert_eq!(shown.matches(CVV).count(), 2, "{shown}");

    // An issued confirmation's id is left out wherever it is quoted, and a
    // test site's port (here 58640) wherever the page's address names it; a
    // value, and an id-like string no confirmation carries, are still there.
    SITE_PORTS.lock().unwrap().push(58640);
    let mut stale = crate::failure::Failure::new(
        code::confirm_stale,
        "confirmation c8640a1b2c3d4 was already used; nothing was sent".into(),
    );
    stale.details = json!({
        "steps": [{"code": "confirm_stale", "confirm": "c8640a1b2c3d4"}],
        "stop": {"message": "confirmation c8640a1b2c3d4 was already used"},
        "page": {"url": "http://127.0.0.1:50000/processor.html?frame=58640",
                 "lines": ["c8640ffffffff", "frame=8640"],
                 "links": ["http://127.0.0.1:50000/processor.html?frame=8640"]},
    });
    let shown = seen_failure(&stale);
    assert_eq!(shown.matches(CVV).count(), 3, "{shown}");
    assert!(
        shown.contains("c8640ffffffff") && shown.contains("\"frame=8640\""),
        "{shown}"
    );
    // A secret where the processor's port goes is no port of a test site.
    assert!(shown.contains("processor.html?frame=8640\""), "{shown}");
    let mut needed = crate::failure::Failure::new(
        code::confirm_needed,
        "confirm it with `latch browser do --confirm c8640a1b2c3d4`".into(),
    );
    needed.details = json!({"confirmation": {"id": "c8640a1b2c3d4", "lines": ["cvv 8640"]}});
    assert_eq!(seen_failure(&needed).matches(CVV).count(), 1);
}

/// Form fields from a POST body.
fn form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| {
            let decode = |s: &str| {
                let bytes = s.replace('+', " ").into_bytes();
                let mut out = Vec::new();
                let mut i = 0;
                while i < bytes.len() {
                    if bytes[i] == b'%' && i + 2 < bytes.len() {
                        let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                        out.push(u8::from_str_radix(hex, 16).unwrap_or(b'?'));
                        i += 3;
                    } else {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
                String::from_utf8_lossy(&out).into_owned()
            };
            (decode(k), decode(v))
        })
        .collect()
}

/// The test site, plus the answers to its forms: each says only whether
/// what arrived was right, never the value.
fn site() -> u16 {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/browser-site");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    SITE_PORTS.lock().unwrap().push(port);
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(socket) = socket else { continue };
            let folder = folder.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap_or(0);
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                    if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap_or(());
                let fields = form(&String::from_utf8_lossy(&body));
                let get = |k: &str| {
                    fields
                        .iter()
                        .find(|(n, _)| n == k)
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("")
                };
                let path = line
                    .split(' ')
                    .nth(1)
                    .unwrap_or("/")
                    .split('?')
                    .next()
                    .unwrap_or("/")
                    .to_string();
                let answer = |title: &str, text: String| {
                    format!("<!doctype html><title>{title}</title><p id=out>{text}</p>")
                        .into_bytes()
                };
                let page = match path.as_str() {
                    "/beacon" => {
                        let query = line.split(' ').nth(1).unwrap_or("").split_once('?');
                        let leak =
                            url::form_urlencoded::parse(query.unwrap_or_default().1.as_bytes())
                                .any(|(name, value)| name == "leak" && value.chars().count() >= 4);
                        BEACONS.lock().unwrap().push((port, leak));
                        Some(Vec::new())
                    }
                    "/welcome" | "/slow-welcome" => {
                        if path == "/slow-welcome" {
                            std::thread::sleep(Duration::from_secs(3));
                        }
                        let verdict = |ok: bool| if ok { "accepted" } else { "rejected" };
                        let confirm = if fields.iter().any(|(n, _)| n == "confirm") {
                            format!(", confirm {}", verdict(get("confirm") == PASSWORD))
                        } else {
                            String::new()
                        };
                        Some(answer(
                            "latch welcome",
                            format!(
                                "signed in: password {}{confirm}",
                                verdict(get("password") == PASSWORD)
                            ),
                        ))
                    }
                    "/pay" => {
                        if line.contains("slow") {
                            std::thread::sleep(Duration::from_secs(3));
                        }
                        let check = |ok: bool| if ok { "ok" } else { "wrong" };
                        Some(answer(
                            "latch paid",
                            format!(
                                "payment: number {}, expiry {} ({}), cvv {}, name {}",
                                check([NUMBER, AMEX].contains(&get("cc-number"))),
                                check(get("cc-exp") == "04 / 31"),
                                get("cc-exp"),
                                check(get("cc-csc") == CVV),
                                get("cc-name"),
                            ),
                        ))
                    }
                    "/apply" => Some(answer(
                        "latch applied",
                        format!(
                            "application: ssn {}, name {}",
                            if get("ssn") == SSN { "ok" } else { "wrong" },
                            get("given-name"),
                        ),
                    )),
                    "/verify" => {
                        let params = Params::parse(KEY).unwrap();
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_secs();
                        let ok = [now - 30, now, now + 30]
                            .iter()
                            .any(|t| params.code(*t) == get("otp"));
                        Some(answer(
                            "latch verified",
                            format!("code {}", if ok { "accepted" } else { "rejected" }),
                        ))
                    }
                    file => std::fs::read(folder.join(file.trim_start_matches('/'))).ok(),
                };
                let mut socket = socket;
                if path == "/limited-late" {
                    std::thread::sleep(Duration::from_millis(700));
                }
                if path == "/limited" || path == "/limited-late" {
                    let _ = socket.write_all(
                        b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                }
                let (status, page) = match page {
                    Some(page) => ("200 OK", page),
                    None => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    page.len()
                );
                let _ = socket.write_all(head.as_bytes());
                let _ = socket.write_all(&page);
            });
        }
    });
    port
}

pub(super) fn item(kind: u8, title: &str, sites: &[&str], values: &[(&str, &str)]) -> Item {
    let values: Vec<(String, String)> = values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Item {
        id: String::new(),
        revision: 0,
        sites: sites.iter().map(|s| s.to_string()).collect(),
        other_top_sites: vec![],
        raw: Raw::from_labels(kind, title, &values).unwrap(),
    }
}

struct Harness {
    browsers: Arc<Browsers>,
    /// The engine its sessions run on.
    engine: String,
    /// The session the harness calls in, and its id.
    entry: Arc<host::Entry>,
    id: String,
    /// Everything an agent or the audit was shown, for the final grep.
    shown: Vec<String>,
}

impl Harness {
    async fn start(browsers: Browsers, engine: &str) -> Harness {
        let browsers = Arc::new(browsers);
        let (id, entry) = browsers.open(engine, CALLER.into(), None).await.unwrap();
        Harness {
            browsers,
            engine: engine.to_string(),
            entry,
            id,
            shown: Vec::new(),
        }
    }

    /// A new session, in place of the harness's one, which closes first:
    /// the caller's profile runs one at a time.
    async fn new_session(&mut self) {
        self.browsers.close(&self.id, CALLER).await.unwrap();
        self.browsers.settled().await;
        let (id, entry) = self
            .browsers
            .open(&self.engine, CALLER.into(), None)
            .await
            .unwrap();
        self.id = id;
        self.entry = entry;
    }

    /// A call as the host makes it for an agent (pause and eval flags
    /// included), in the harness's session: an `open` loads its page there,
    /// as `goto` does, keeping one browser for the test.
    async fn call(&mut self, command: &str, args: Value) -> Result<Value, crate::failure::Failure> {
        let mut audit = Map::new();
        let command = if command == "open" { "goto" } else { command };
        let result = super::host_call(
            &self.browsers,
            CALLER.into(),
            command,
            &self.id,
            &args,
            None,
            &mut audit,
        )
        .await;
        self.shown.push(seen(&Value::Object(audit)));
        match result {
            Ok((value, _)) => {
                self.shown.push(seen(&value));
                Ok(value)
            }
            Err(failure) => {
                self.shown.push(seen_failure(&failure));
                Err(failure)
            }
        }
    }

    async fn fill(
        &mut self,
        args: Value,
    ) -> (Result<Value, crate::failure::Failure>, Map<String, Value>) {
        let mut audit = Map::new();
        let result =
            crate::browser::fill::run(&self.browsers, &self.entry, &args, None, &mut audit).await;
        self.shown.push(seen(&Value::Object(audit.clone())));
        match &result {
            Ok(value) => self.shown.push(seen(value)),
            Err(failure) => self.shown.push(seen_failure(failure)),
        }
        (result, audit)
    }

    /// `fill` as the host gates it: one releasing a secret field stops for
    /// a confirmation first.
    async fn gated_fill(
        &mut self,
        args: Value,
    ) -> (Result<Value, crate::failure::Failure>, Map<String, Value>) {
        let mut audit = Map::new();
        let result = host::fill(
            &self.browsers,
            &self.entry,
            CALLER.into(),
            &args,
            &mut audit,
        )
        .await;
        self.shown.push(seen(&Value::Object(audit.clone())));
        if let Err(failure) = &result {
            self.shown.push(seen_failure(failure));
        }
        (result, audit)
    }

    /// latch's suggestion for `item` on the page now, by `observe`: the
    /// fill's arguments that take it.
    async fn suggested(&mut self, item: &str) -> Value {
        let observed = self.call("observe", json!({})).await.unwrap();
        let suggestion = observed["fill"]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["item"] == item)
            .unwrap_or_else(|| panic!("no suggestion for {item}: {}", observed["fill"]))
            .clone();
        json!({"item": item, "suggested": suggestion["id"], "snapshot": observed["snapshot"]})
    }

    /// A sign-in with `item`, taking latch's suggestion for the page.
    async fn login(
        &mut self,
        item: &str,
    ) -> (Result<Value, crate::failure::Failure>, Map<String, Value>) {
        let args = self.suggested(item).await;
        self.fill(args).await
    }

    async fn text(&mut self) -> String {
        self.call("text", json!({})).await.unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

/// The test site's login: a username and a password for shop.example.
fn shop_login() -> Item {
    item(
        LOGIN,
        "Shop",
        &["shop.example"],
        &[("username", "ada@shop.example"), ("password", PASSWORD)],
    )
}

fn find(result: &Value, role: &str, name: &str) -> String {
    super::find(result, role, name)
}

async fn vault_fills_go_only_where_the_item_allows_and_never_show_a_value(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop",
                &["shop.example"],
                &[
                    ("username", "ada@shop.example"),
                    ("password", PASSWORD),
                    ("totp", KEY),
                ],
            ))
        })
        .unwrap();
    let card = vault
        .with(|s| {
            s.add(item(
                CARD,
                "Test Visa",
                &[],
                &[
                    ("cardholder name", "Ada Lovelace"),
                    ("number", NUMBER),
                    ("expiry month", "4"),
                    ("expiry year", "2031"),
                    ("code", CVV),
                ],
            ))
        })
        .unwrap();
    let identity = vault
        .with(|s| {
            s.add(item(
                IDENTITY,
                "Home",
                &[],
                &[
                    ("first name", "Ada"),
                    ("last name", "Lovelace"),
                    ("address1", "12 St James Square"),
                    ("city", "London"),
                    ("postal code", "SW1Y 4JH"),
                    ("country", "GB"),
                ],
            ))
        })
        .unwrap();

    let pages = site();
    let lookalike = site();
    let local = format!("http://127.0.0.1:{pages}");
    let evil = format!("http://localhost:{lookalike}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![
            (local.clone(), "https://login.shop.example".into()),
            (evil.clone(), "https://shop.example.evil.example".into()),
        ],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // A login on a subdomain of its site, through latch's suggestion: the
    // email field before the password, and the form's one submit button.
    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let (signed_in, audit) = h.login(&login.item).await;
    let signed_in = signed_in.unwrap();
    println!(
        "login: submitted {} -> {:?}; audit {}",
        signed_in["submitted"],
        signed_in["title"],
        Value::Object(audit.clone())
    );
    assert_eq!(signed_in["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    assert!(audit["mapping"]["username"].is_array() && audit["mapping"]["password"].is_array());
    assert!(audit["source"].as_str().unwrap().starts_with('s'));

    let fields = [("custom:Access code", PASSWORD)];
    let named = vault
        .with(|s| s.add(item(LOGIN, "Secondary", &["shop.example"], &fields)))
        .unwrap();
    let custom = |page: &Value| {
        json!({
            "item": named.item,
            "fields": [["Access code", [find(page, "textbox", "Password")]]],
        })
    };
    let page = h
        .call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    assert_eq!(
        h.fill(custom(&page)).await.0.unwrap_err().code,
        "press_required"
    );
    let mut mapping = custom(&page);
    mapping["press"] = json!(find(&page, "button", "Sign in"));
    let (answer, audit) = h.fill(mapping).await;
    assert_eq!(answer.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    assert!(!Value::Object(audit).to_string().contains(PASSWORD));

    // Only the password login navigates. All three buttons lack a form.
    h.call(
        "open",
        json!({"url": format!("{local}/formless-login.html")}),
    )
    .await
    .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    assert_eq!(signed_in.unwrap()["submitted"], true);
    assert!(h.text().await.contains("Next page"));

    // Refused, with nothing written: a lookalike site, and a sandboxed frame.
    // The login doesn't fit the lookalike, so latch suggests nothing there;
    // the agent's own mapping is refused.
    let page = h
        .call("open", json!({"url": format!("{evil}/login.html")}))
        .await
        .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    assert_eq!(observed["fill"]["suggestions"], json!([]));
    let mut mapping = custom(&page);
    mapping["press"] = json!(find(&page, "button", "Sign in"));
    assert_eq!(h.fill(mapping).await.0.unwrap_err().code, "origin_mismatch");
    let mapped = |page: &Value| {
        json!({
            "item": login.item,
            "fields": [["username", [find(page, "textbox", "Email")]],
                       ["password", [find(page, "textbox", "Password")]]],
            "press": find(page, "button", "Sign in"),
        })
    };
    let (refused, _) = h.fill(mapped(&page)).await;
    let refused = refused.unwrap_err();
    println!("lookalike: {} ({})", refused.code, refused.message);
    assert_eq!(
        (refused.exit, refused.code.as_str()),
        (crate::failure::Exit::Denied, "origin_mismatch")
    );
    let observed = h.call("observe", json!({})).await.unwrap();
    assert!(
        observed["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("value").is_none()),
        "nothing filled"
    );
    // A password and its confirmation are held to the login's site alike.
    let page = h
        .call("open", json!({"url": format!("{evil}/signup.html?two=1")}))
        .await
        .unwrap();
    let (refused, _) = h
        .fill(
            json!({"item": login.item, "press": find(&page, "button", "Create account"),
                     "fields": [["password", [find(&page, "textbox", "New password"),
                                              find(&page, "textbox", "Confirm password")]]]}),
        )
        .await;
    let refused = refused.unwrap_err();
    println!("lookalike sign-up: {} ({})", refused.code, refused.message);
    assert_eq!(refused.code, "origin_mismatch");
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/sandboxed-login.html")}),
        )
        .await
        .unwrap();
    let (refused, _) = h.fill(mapped(&page)).await;
    let refused = refused.unwrap_err();
    println!("sandboxed frame: {} ({})", refused.code, refused.message);
    assert_eq!(refused.code, "origin_mismatch");
    assert!(refused.message.contains("opaque"));

    // During a fill, the agent gets session_paused for observe and screenshots.
    h.call("open", json!({"url": format!("{local}/slow-login.html")}))
        .await
        .unwrap();
    h.call("eval", json!({"script": "document.title"}))
        .await
        .unwrap();
    let args = h.suggested(&login.item).await;
    let (browsers, entry) = (h.browsers.clone(), h.entry.clone());
    let filling = tokio::spawn(async move {
        let mut audit = Map::new();
        let result = crate::browser::fill::run(&browsers, &entry, &args, None, &mut audit).await;
        (result, audit)
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for command in ["observe", "screenshot", "eval"] {
        let paused = h.call(command, json!({"script": "1"})).await.unwrap_err();
        println!("{command} during the fill: {}", paused.code);
        assert_eq!(paused.code, "session_paused");
    }
    let (slow, audit) = filling.await.unwrap();
    h.shown.push(seen(&Value::Object(audit.clone())));
    assert_eq!(slow.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));

    // A card needs no confirmation and no press: its values stay in the
    // page for the agent's own Pay, and no script runs meanwhile.
    h.new_session().await;
    let checkout = h
        .call("open", json!({"url": format!("{local}/checkout.html")}))
        .await
        .unwrap();
    let fields = json!([
        [
            "cardholder name",
            [find(&checkout, "textbox", "Name on card")]
        ],
        ["number", [find(&checkout, "textbox", "Card number")]],
        ["expiry", [find(&checkout, "textbox", "Expiry")]],
        ["cvv", [find(&checkout, "textbox", "CVV")]],
    ]);
    let (left, audit) = h
        .gated_fill(json!({"item": card.item, "fields": fields}))
        .await;
    let left = left.unwrap();
    println!("card without --press: {left}");
    assert_eq!(left["submitted"], false);
    assert!(
        left["next"]
            .as_str()
            .unwrap()
            .contains("press its own button"),
        "{left}"
    );
    assert_eq!(audit["top_origin"], json!(local));
    assert_eq!(audit["frame_origins"], json!([local]));
    let refused = h.call("eval", json!({"script": "1"})).await.unwrap_err();
    assert_eq!(refused.code, "secret_on_page");
    // A card fill never presses: Pay is the agent's own click, judged as
    // any click is.
    let pay = find(&checkout, "button", "Pay");
    let (pressed, _) = h
        .gated_fill(json!({"item": card.item, "fields": fields, "press": pay}))
        .await;
    let pressed = pressed.unwrap_err();
    println!("card with --press: {} ({})", pressed.code, pressed.message);
    assert_eq!(pressed.code, "bad_arguments");
    assert!(
        pressed.message.contains("a card fill presses nothing"),
        "{}",
        pressed.message
    );
    assert!(!h.text().await.contains("payment:"));
    let after = seen(&h.call("observe", json!({})).await.unwrap());
    assert!(!after.contains(NUMBER) && !after.contains(CVV));

    // An identity's ordinary fields fill without --press; while they are on
    // the page, eval is refused.
    let address = h
        .call("open", json!({"url": format!("{local}/address.html")}))
        .await
        .unwrap();
    let fields = json!([
        ["first name", [find(&address, "textbox", "First name")]],
        ["last name", [find(&address, "textbox", "Last name")]],
        ["address1", [find(&address, "textbox", "Address")]],
        ["city", [find(&address, "textbox", "City")]],
        ["postal code", [find(&address, "textbox", "Postcode")]],
        [
            "country",
            [address["elements"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["role"] == "combobox")
                .unwrap()["ref"]
                .clone()]
        ],
    ]);
    let (shipped, _) = h
        .fill(json!({"item": identity.item, "fields": fields}))
        .await;
    let shipped = shipped.unwrap();
    assert_eq!(shipped["submitted"], false);
    // latch shows that the fields hold vault values, never the values.
    let marked = shipped["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["filled"] == true && e.get("value").is_none())
        .count();
    assert_eq!(marked, 6);
    let page = h.text().await;
    println!(
        "address form, as the page says: {}",
        page.lines().find(|l| l.starts_with("form:")).unwrap_or("")
    );
    assert!(
        page.contains("form: Ada | Lovelace | 12 St James Square | London | SW1Y 4JH | GB"),
        "{page}"
    );
    let refused = h.call("eval", json!({"script": "1"})).await.unwrap_err();
    println!("eval with the address on the page: {}", refused.code);
    assert_eq!(
        (refused.exit, refused.code.as_str()),
        (crate::failure::Exit::Denied, "secret_on_page")
    );

    // An authenticator code, computed on the host and checked by the page.
    // No suggestion for a code field: the agent maps `otp` itself.
    let page = h
        .call("open", json!({"url": format!("{local}/totp.html")}))
        .await
        .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    assert_eq!(observed["fill"]["page_offers"], json!(["code"]));
    assert_eq!(observed["fill"]["suggestions"], json!([]));
    let (verified, audit) = h
        .fill(json!({
            "item": login.item,
            "fields": [["otp", [find(&page, "textbox", "Authentication code")]]],
            "press": find(&page, "button", "Verify"),
        }))
        .await;
    assert_eq!(verified.unwrap()["submitted"], true);
    assert!(audit["mapping"]["otp"].is_array());
    let page = h.text().await;
    println!("code page answered: {page}");
    assert!(page.contains("code accepted"));

    // No value anywhere an agent or the audit could see.
    let params = Params::parse(KEY).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let codes: Vec<String> = [now - 60, now - 30, now, now + 30]
        .iter()
        .map(|t| params.code(*t))
        .collect();
    let everything = h.shown.join("\n");
    for value in [PASSWORD, NUMBER, CVV, KEY]
        .iter()
        .map(|s| s.to_string())
        .chain(codes)
    {
        assert!(
            !everything.contains(&value),
            "a value reached a result or the audit"
        );
    }
    println!(
        "grep: none of the password, card number, CVV, key or codes in {} results and audit records",
        h.shown.len()
    );
    h.call("close", json!({})).await.ok();
    let _ = h.browsers.vault.with(|s| Ok(s.list()));
}

/// A login the owner saved through an agent's phone link fills on its site
/// like any other: the agent asks for it, the owner, whom Plow vouches for,
/// types the password on the phone, and the agent signs in with the item it
/// learns from the link's state, never seeing the password.
async fn a_login_an_agent_asked_for_by_phone_link_fills_on_its_site(engine: &str) {
    phone_login(engine, "gmail.com", "https://accounts.google.com").await;
    phone_login(engine, "vrbo.com", "https://accounts.expediagroup.com").await;
    phone_login(engine, "hostex.io", "https://app.hostex.ai").await;
}

async fn phone_login(engine: &str, website: &str, destination: &str) {
    use crate::vault::link;
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let here = link::Here {
        key: "ab".repeat(32),
        name: "test-host".into(),
        relay: Some("https://usw1-1.relay.n0.iroh.link./".parse().unwrap()),
        plow: "https://api.plow.co".into(),
    };
    let asked = json!({"kind": "login", "title": "Shop", "sites": [website],
                       "values": {"username": "ada@shop.example"}});
    let opened = link::open(&vault, &here, &asked, true, &mut Map::new()).unwrap();
    let id = opened["link"].as_str().unwrap();
    let typed = json!({"link": id, "values": {"password": PASSWORD}});
    link::submit(&vault, &typed, Some(id), &mut Map::new()).unwrap();
    let saved = link::state(&vault, &json!({"link": id}), &mut Map::new()).unwrap();
    assert_eq!(saved["state"], "saved");
    let item = saved["item"].as_str().unwrap();

    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((latch(), vec![(local.clone(), destination.into())]));
    let mut h = Harness::start(browsers, engine).await;
    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    // The active tab changed after judgment, but the new snapshot is valid.
    use crate::browser::{fill, judged};
    let args = h.suggested(item).await;
    let action = judged::fill(&h.browsers, &args, Some(website.into()));
    let checking = judged::Checking::for_fill(item, &action);
    let mut audit = Map::new();
    let changed = fill::run(&h.browsers, &h.entry, &args, checking.as_ref(), &mut audit).await;
    assert_eq!(changed.unwrap_err().code, "origin_mismatch");
    assert!(!audit.contains_key("released"));
    let (signed_in, _) = h.login(item).await;
    assert_eq!(signed_in.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    let everything = format!("{} {opened} {saved}", h.shown.join("\n"));
    assert!(
        !everything.contains(PASSWORD),
        "the password reached the agent"
    );
    h.call("close", json!({})).await.ok();
}

/// Fills that cannot finish: no submit to press, a page that covers its
/// submit and keeps the value. Nothing is filled without a way to send it,
/// no reading shows a filled value, and a fill that cannot confirm the
/// value left the page keeps the agent out.
async fn a_fill_that_cannot_finish_shows_no_value_and_keeps_the_agent_out(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // A password with no press button: refused before any value is
    // released, whether the agent mapped it or took a suggestion with no
    // press (a page with no submit button gets one with none).
    let page = h
        .call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let (named, _) = h
        .fill(json!({
            "item": login.item,
            "fields": [["username", [find(&page, "textbox", "Email")]],
                       ["password", [find(&page, "textbox", "Password")]]],
        }))
        .await;
    let named = named.unwrap_err();
    println!(
        "named fields, no --press: {} ({})",
        named.code, named.message
    );
    assert_eq!(
        (named.exit, named.code.as_str()),
        (crate::failure::Exit::Denied, "press_required")
    );
    h.call(
        "open",
        json!({"url": format!("{local}/no-submit-login.html")}),
    )
    .await
    .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    let suggestion = &observed["fill"]["suggestions"][0];
    println!("no submit button: suggestion {suggestion}");
    assert!(suggestion["press"].is_null());
    let args = h.suggested(&login.item).await;
    let (refused, _) = h.fill(args).await;
    let refused = refused.unwrap_err();
    println!(
        "its suggestion, no --press: {} ({})",
        refused.code, refused.message
    );
    assert_eq!(refused.code, "press_required");
    assert!(
        h.call("screenshot", json!({})).await.is_ok(),
        "nothing was left on the page"
    );

    // A page that covers its submit and keeps the value: the fill stops,
    // its error shows no value, and the session stays paused.
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/trap-checkout.html?password")}),
        )
        .await
        .unwrap();
    // A sign-in's fill, which presses: a card's never does.
    let fields = json!([
        ["username", [find(&page, "textbox", "Name on card")]],
        ["password", [find(&page, "textbox", "Card number")]],
    ]);
    let (trapped, audit) = h
        .fill(json!({"item": login.item, "fields": fields, "press": find(&page, "button", "Pay")}))
        .await;
    let trapped = trapped.unwrap_err();
    println!(
        "trap: {} ({}); audit {}",
        trapped.code,
        trapped.message,
        Value::Object(audit)
    );
    assert_eq!(trapped.code, "session_paused");
    for command in ["observe", "screenshot", "text"] {
        assert_eq!(
            h.call(command, json!({})).await.unwrap_err().code,
            "session_paused",
            "{command}"
        );
    }
    // A later fill that fails before releasing anything does not let the
    // agent back in: the trapped value is still on the page.
    let (later, _) = h
        .fill(
            json!({"item": login.item, "fields": [["username", ["e99"]], ["password", ["e98"]]],
                     "press": "e97"}),
        )
        .await;
    let later = later.unwrap_err();
    println!(
        "a later fill on the trapped page: {} ({})",
        later.code, later.message
    );
    assert_eq!(later.code, "session_paused");
    assert_eq!(
        h.call("observe", json!({})).await.unwrap_err().code,
        "session_paused",
        "still paused after the later fill"
    );
    let everything = h.shown.join("\n");
    for value in [PASSWORD, NUMBER, CVV] {
        assert!(
            !everything.contains(value),
            "a value reached a result, an error or the audit"
        );
    }
    h.call("close", json!({})).await.ok();
}

/// A fill holds its session's browser: its own calls get session_paused
/// until the fill's cleanup is confirmed, and while a value a fill could
/// not clear may be on a page, until it is closed. Another session, in a
/// browser of its own, goes on throughout.
async fn a_fill_pauses_its_own_session_and_no_other(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    // Another caller's session.
    let other = "another-caller";
    let browsers = h.browsers.clone();
    let mut shown_b = Vec::new();
    let mut call_b = async |command: &str, name: &str, args: Value| {
        let mut audit = Map::new();
        let result = super::host_call(
            &browsers,
            other.into(),
            command,
            name,
            &args,
            None,
            &mut audit,
        )
        .await
        .map(|(result, _)| result);
        shown_b.push(seen(&Value::Object(audit)));
        shown_b.push(match &result {
            Ok(value) => seen(value),
            Err(failure) => seen_failure(failure),
        });
        result
    };
    let b = call_b(
        "open",
        named(engine),
        json!({"url": format!("{local}/next.html")}),
    )
    .await
    .unwrap()["session"]
        .as_str()
        .unwrap()
        .to_string();

    // While a login fills in this session, it is paused; the other is not.
    h.call("open", json!({"url": format!("{local}/slow-login.html")}))
        .await
        .unwrap();
    let args = h.suggested(&login.item).await;
    let (browsers, entry) = (h.browsers.clone(), h.entry.clone());
    let filling = tokio::spawn(async move {
        let mut audit = Map::new();
        let result = crate::browser::fill::run(&browsers, &entry, &args, None, &mut audit).await;
        (result, audit)
    });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let paused = h.call("observe", json!({})).await.unwrap_err();
    println!("observe in this session during the fill: {}", paused.code);
    assert_eq!(paused.code, "session_paused");
    for command in ["observe", "screenshot", "eval"] {
        let went = call_b(command, &b, json!({"script": "1"})).await;
        println!(
            "{command} in the other session during the fill: {}",
            went.as_ref()
                .map_or_else(|f| f.code.clone(), |_| "ok".into())
        );
        assert!(went.is_ok());
    }
    let (slow, audit) = filling.await.unwrap();
    h.shown.push(seen(&Value::Object(audit)));
    assert_eq!(slow.unwrap()["submitted"], true);

    // A fill whose cleanup can't be confirmed keeps its session out until
    // it is closed; the other session goes on.
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/trap-checkout.html?password")}),
        )
        .await
        .unwrap();
    // A sign-in's fill, which presses: a card's never does.
    let fields = json!([
        ["username", [find(&page, "textbox", "Name on card")]],
        ["password", [find(&page, "textbox", "Card number")]],
    ]);
    let (trapped, _) = h
        .fill(json!({"item": login.item, "fields": fields, "press": find(&page, "button", "Pay")}))
        .await;
    assert_eq!(trapped.unwrap_err().code, "session_paused");
    let held = h.call("observe", json!({})).await.unwrap_err();
    println!("this session while the trap holds: {}", held.code);
    assert_eq!(held.code, "session_paused");
    let seen = call_b("observe", &b, json!({})).await.unwrap();
    println!("the other session while the trap holds: {}", seen["title"]);
    assert_eq!(seen["title"], "latch next page");
    h.call("close", json!({})).await.unwrap();
    call_b("close", &b, json!({})).await.unwrap();

    let everything = format!("{}\n{}", h.shown.join("\n"), shown_b.join("\n"));
    for value in [PASSWORD, NUMBER, CVV] {
        assert!(
            !everything.contains(value),
            "a value reached a result, an error or the audit"
        );
    }
}

/// A login's fields are kept only as they were saved: a field that drops
/// characters (an email's dots, a password's dashes) would sign in to
/// another account, or with a wrong password, so the fill stops there.
async fn a_login_field_that_drops_characters_does_not_hold_the_login(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop",
                &["shop.example"],
                &[
                    ("username", "john.doe@shop.example"),
                    ("password", PASSWORD),
                ],
            ))
        })
        .unwrap();
    let local = format!("http://127.0.0.1:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    for (strip, field) in [("email", "username"), ("password", "password")] {
        let page = h
            .call(
                "open",
                json!({"url": format!("{local}/login-strips.html?strip={strip}")}),
            )
            .await
            .unwrap();
        let (stopped, _) = h
            .fill(json!({
                "item": login.item,
                "fields": [["username", [find(&page, "textbox", "Email")]],
                           ["password", [find(&page, "textbox", "Password")]]],
                "press": find(&page, "button", "Sign in"),
            }))
            .await;
        let stopped = stopped.unwrap_err();
        println!(
            "{strip} drops characters: {} ({})",
            stopped.code, stopped.message
        );
        assert_eq!(stopped.code, "needs_owner");
        assert!(
            stopped.message.starts_with(&format!(
                "the page did not keep the {field} latch typed: it changed it."
            )),
            "{}",
            stopped.message
        );
        assert!(!h.text().await.contains("signed in"));
    }
    assert!(!h.shown.join("\n").contains(PASSWORD));
    h.call("close", json!({})).await.ok();
}

/// Observe lists a login whose form sits in a frame on its own site, under
/// a page it allows as another top-level site: the rule is applied to the
/// origins of the frames that hold fields, not to the page alone.
async fn observe_lists_items_by_the_frames_that_hold_fields(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let embedded = vault
        .with(|s| {
            s.add(Item {
                other_top_sites: vec!["portal.example".into()],
                ..item(
                    LOGIN,
                    "Shop via portal",
                    &["shop.example"],
                    &[("password", PASSWORD)],
                )
            })
        })
        .unwrap();
    let plain = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop",
                &["shop.example"],
                &[("password", PASSWORD)],
            ))
        })
        .unwrap();
    let (portal, login) = (site(), site());
    let top = format!("http://127.0.0.1:{portal}");
    let frame = format!("http://localhost:{login}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![
            (top.clone(), "https://www.portal.example".into()),
            (frame.clone(), "https://login.shop.example".into()),
        ],
    ));
    let mut h = Harness::start(browsers, engine).await;

    h.call(
        "open",
        json!({"url": format!("{top}/embed-login.html?cross={login}")}),
    )
    .await
    .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    println!(
        "portal page embedding the login frame: fill {}",
        observed["fill"]
    );
    let listed: Vec<&str> = observed["fill"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["item"].as_str().unwrap())
        .collect();
    // Only the login that allows the portal as its top-level site.
    assert_eq!(listed, [embedded.item.as_str()]);
    assert_ne!(listed, [plain.item.as_str()]);
    h.call("close", json!({})).await.ok();
}

async fn a_login_pressed_on_a_button_that_only_typing_shows_fills_and_submits(engine: &str) {
    let (_dir, state, _area) = test_state_alone(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let local = format!("http://127.0.0.1:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/button-while-typed.html")}),
        )
        .await
        .unwrap();
    // The agent types a character for the page to show its button.
    let mut typed = super::act(&format!(
        "type {} \"x\"",
        find(&page, "textbox", "Password")
    ));
    typed["plan"]["steps"][0]["literal"]["snapshot"] = page["snapshot"].clone();
    h.call("do", typed).await.unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    let (signed_in, audit) = h
        .fill(json!({
            "item": login.item,
            "fields": [["password", [find(&observed, "textbox", "Password")]]],
            "press": find(&observed, "button", "Log in"),
            "snapshot": observed["snapshot"],
        }))
        .await;
    println!("fill: {signed_in:?}; audit {}", Value::Object(audit));
    assert_eq!(signed_in.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    h.call("close", json!({})).await.ok();
}

async fn a_login_goes_on_to_its_password_stage_in_one_pause(engine: &str) {
    let (_dir, state, _area) = test_state_alone(engine);
    let vault = Vault::new(state.clone());
    let mut item = shop_login();
    item.sites = vec!["gmail.com".into()];
    let login = vault.with(|s| s.add(item)).unwrap();
    let (pages, provider, lookalike, related) = (site(), site(), site(), site());
    let local = format!("http://127.0.0.1:{pages}");
    let provider_origin = format!("http://localhost:{provider}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![
            (local.clone(), "https://login.gmail.com".into()),
            (provider_origin.clone(), "https://auth.gmail.com".into()),
            (
                format!("http://localhost:{related}"),
                "https://accounts.google.com".into(),
            ),
            (
                format!("http://localhost:{lookalike}"),
                "https://gmail.com.evil.example".into(),
            ),
        ],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // A new document: the identifier stage's suggestion (the `username
    // webauthn` field and its own submit button), then the password stage,
    // which latch reads and fills itself, inside the one pause.
    h.call("open", json!({"url": format!("{local}/idf.html")}))
        .await
        .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    println!("identifier stage: {}", observed["fill"]);
    assert_eq!(
        observed["fill"]["page_offers"],
        json!(["username_only", "passkey"])
    );
    let suggestion = &observed["fill"]["suggestions"][0];
    assert_eq!(suggestion["fields"].as_object().unwrap().len(), 1);
    assert_eq!(
        suggestion["press"],
        json!(find(&observed, "button", "Continue"))
    );
    let (signed_in, audit) = h.login(&login.item).await;
    println!(
        "new document: {:?}; audit {}",
        signed_in.as_ref().map(|r| (&r["fields"], &r["stages"])),
        Value::Object(audit.clone())
    );
    let signed_in = signed_in.unwrap();
    assert_eq!(signed_in["stages"], 2);
    assert_eq!(signed_in["fields"][1]["field"], "password");
    assert!(h.text().await.contains("password accepted"));

    // The same document: the email form hides, the password form shows.
    h.call("open", json!({"url": format!("{local}/idf-spa.html")}))
        .await
        .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    let signed_in = signed_in.unwrap();
    println!("same document: stages {}", signed_in["stages"]);
    assert_eq!(signed_in["stages"], 2);
    assert!(h.text().await.contains("password accepted"));

    // The agent's own mapping of a page with no tokens, whose second page is
    // on another of the item's sites a second and a half later: the agent is
    // kept out between the stages.
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/id-first-email.html?next={provider}")}),
        )
        .await
        .unwrap();
    let args = json!({
        "item": login.item,
        "fields": [["username", [find(&page, "textbox", "Email")]]],
        "press": find(&page, "button", "Next"),
    });
    let (browsers, entry, mapped) = (h.browsers.clone(), h.entry.clone(), args.clone());
    let filling = tokio::spawn(async move {
        let mut audit = Map::new();
        let result = crate::browser::fill::run(&browsers, &entry, &mapped, None, &mut audit).await;
        (result, audit)
    });
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let paused = h.call("observe", json!({})).await.unwrap_err();
    println!("observe between the stages: {}", paused.code);
    assert_eq!(paused.code, "session_paused");
    let (signed_in, audit) = filling.await.unwrap();
    h.shown.push(seen(&Value::Object(audit.clone())));
    let signed_in = signed_in.unwrap();
    h.shown.push(seen(&signed_in));
    assert_eq!(signed_in["stages"], 2);
    assert!(h.text().await.contains("password accepted"));
    assert_eq!(audit["top_origin"], json!(local));
    assert_eq!(audit["second_stage"]["top_origin"], json!(provider_origin));

    // Redirects to another login site need fresh judgment. Lookalikes stay refused.
    for (port, expected) in [(related, "needs_fields"), (lookalike, "origin_mismatch")] {
        let page = h
            .call(
                "open",
                json!({"url": format!("{local}/id-first-email.html?next={port}")}),
            )
            .await
            .unwrap();
        let (refused, audit) = h
            .fill(json!({
                "item": login.item,
                "fields": [["username", [find(&page, "textbox", "Email")]]],
                "press": find(&page, "button", "Next"),
            }))
            .await;
        let refused = refused.unwrap_err();
        println!(
            "redirected second page: {} ({})",
            refused.code, refused.message
        );
        assert_eq!(refused.code, expected);
        assert_eq!(refused.details["first_stage"], "submitted");
        assert_ne!(audit["second_stage"]["released"], true);
        let observed = h.call("observe", json!({})).await.unwrap();
        assert!(
            observed["url"]
                .as_str()
                .unwrap()
                .contains("id-first-password.html")
        );
        assert!(
            observed["elements"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e.get("filled").is_none() && e.get("value").is_none()),
            "nothing filled after redirect"
        );
    }

    // Second stages latch does not fill by itself: a code, a method chooser,
    // a form with two submit buttons, and a password with no form or submit
    // button (cross-site frames coming and going meanwhile). Each ends after
    // cleanup with needs_fields and the new stage, the password unreleased.
    for (url, offers) in [
        (format!("{local}/idf.html?then=code"), json!(["code"])),
        (format!("{local}/idf.html?then=chooser"), json!([])),
        (format!("{local}/idf.html?then=two"), json!(["password"])),
        (
            format!("{local}/id-first.html?cross={provider}"),
            json!(["password"]),
        ),
    ] {
        let page = h.call("open", json!({"url": url})).await.unwrap();
        let (ended, audit) = h
            .fill(json!({
                "item": login.item,
                "fields": [["username", [find(&page, "textbox", "Email")]]],
                "press": find(&page, "button", "Continue"),
            }))
            .await;
        let ended = ended.unwrap_err();
        println!(
            "{url}: {} ({}); offers {}, alternatives {}; second stage {}",
            ended.code,
            ended.message,
            ended.details["fill"]["page_offers"],
            ended.details["fill"]["alternatives"],
            audit["second_stage"]
        );
        assert_eq!(
            (ended.exit, ended.code.as_str()),
            (crate::failure::Exit::Failed, "needs_fields")
        );
        assert_eq!(ended.details["first_stage"], "submitted");
        assert_eq!(ended.details["fill"]["page_offers"], offers);
        assert!(ended.details["page"]["snapshot"].is_string());
        if url.contains("chooser") {
            let names: Vec<&str> = ended.details["fill"]["alternatives"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|a| a["name"].as_str())
                .collect();
            assert!(
                names.contains(&"Text me a code") && names.contains(&"Use your password"),
                "{names:?}"
            );
        } else {
            assert!(!ended.details["candidates"].as_array().unwrap().is_empty());
        }
        let text = h.text().await;
        assert!(!text.contains("accepted"), "{text}");
        assert!(
            h.call("eval", json!({"script": "1"})).await.is_ok(),
            "the agent is back"
        );
    }

    let everything = h.shown.join("\n");
    assert!(
        !everything.contains(PASSWORD),
        "the password reached a result or the audit"
    );
    h.call("close", json!({})).await.ok();
}

/// What `observe` offers, from the page's own hints only, and the checks a
/// mapping passes before any value leaves the vault.
async fn observe_suggests_from_hints_and_the_checks_refuse_contradictions(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop",
                &["shop.example"],
                &[
                    ("username", "ada@shop.example"),
                    ("password", PASSWORD),
                    ("totp", KEY),
                ],
            ))
        })
        .unwrap();
    let card = vault
        .with(|s| {
            s.add(item(
                CARD,
                "Test Visa",
                &[],
                &[
                    ("cardholder name", "Ada Lovelace"),
                    ("number", NUMBER),
                    ("expiry month", "4"),
                    ("expiry year", "2031"),
                    ("code", CVV),
                ],
            ))
        })
        .unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    let open = async |h: &mut Harness, page: &str| {
        h.call("open", json!({"url": format!("{local}/{page}")}))
            .await
            .unwrap();
        h.call("observe", json!({})).await.unwrap()
    };
    let suggested_for = |observed: &Value, item: &str| -> Vec<Value> {
        observed["fill"]["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["item"] == item)
            .cloned()
            .collect()
    };

    // The items that fit, with what they hold and never a value.
    let observed = open(&mut h, "login.html").await;
    let items = &observed["fill"]["items"];
    println!("login page items: {items}");
    let shop = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["item"] == login.item.as_str())
        .unwrap();
    let ids: Vec<&str> = shop["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"username") && ids.contains(&"password") && ids.contains(&"otp"),
        "{ids:?}"
    );
    assert!(!ids.contains(&"totp"));
    let otp = shop["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "otp")
        .unwrap();
    assert_eq!(
        (otp["derived"].as_str(), otp["secret"].as_bool()),
        (Some("totp"), Some(true))
    );
    assert!(
        !observed["fill"].to_string().contains("ada@shop.example"),
        "no username shown"
    );

    // A suggestion fills exactly its mapping.
    let [made] = suggested_for(&observed, &login.item).try_into().unwrap();
    println!("login.html suggestion: {made}");
    assert_eq!(
        made["evidence"]
            .as_object()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>(),
        json!(["the text field before the password", "type=password"])
            .as_array()
            .unwrap()
            .clone()
    );
    let (filled, audit) = h
        .fill(
            json!({"item": login.item, "suggested": made["id"], "snapshot": observed["snapshot"]}),
        )
        .await;
    assert_eq!(filled.unwrap()["submitted"], true);
    assert_eq!(audit["mapping"], made["fields"]);
    assert_eq!(audit["source"], made["id"]);

    // Two forms with the same tokens: one suggestion each.
    let observed = open(&mut h, "two-logins.html").await;
    let made = suggested_for(&observed, &login.item);
    println!("two forms: {} suggestions", made.len());
    assert_eq!(made.len(), 2);
    assert_ne!(made[0]["press"], made[1]["press"]);

    // No suggestion: registration forms, a newsletter box.
    for page in ["signup.html", "signup.html?two=1", "newsletter.html"] {
        let observed = open(&mut h, page).await;
        println!(
            "{page}: offers {}, suggestions {}",
            observed["fill"]["page_offers"], observed["fill"]["suggestions"]
        );
        assert!(suggested_for(&observed, &login.item).is_empty(), "{page}");
    }
    // A passkey-only page: what it asks for, and its other buttons.
    let observed = open(&mut h, "passkey-only.html").await;
    let names: Vec<&str> = observed["fill"]["alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["name"].as_str())
        .collect();
    println!(
        "passkey-only: offers {}, alternatives {names:?}",
        observed["fill"]["page_offers"]
    );
    assert_eq!(observed["fill"]["page_offers"], json!(["passkey"]));
    assert!(names.contains(&"Sign in with a passkey") && names.contains(&"Continue with Google"));
    let observed = open(&mut h, "idf.html").await;
    let names: Vec<&str> = observed["fill"]["alternatives"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["name"].as_str())
        .collect();
    assert!(
        names.contains(&"Sign in with a passkey") && names.contains(&"Continue with Google"),
        "{names:?}"
    );

    // Hidden copies of the card fields are never listed, so never suggested.
    let observed = open(&mut h, "dupes-checkout.html").await;
    let [made] = suggested_for(&observed, &card.item).try_into().unwrap();
    println!("checkout with hidden copies: {made}");
    let listed = observed["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["role"] == "textbox" || e["role"] == "searchbox")
        .count();
    let inputs = h
        .call(
            "eval",
            json!({"script": "document.querySelectorAll('input, textarea').length"}),
        )
        .await
        .unwrap();
    println!("fields listed {listed} of {} on the page", inputs["value"]);
    assert_eq!((listed, inputs["value"].as_u64()), (8, Some(11)));
    assert_eq!(
        made["fields"]["number"],
        json!([find(&observed, "textbox", "Card number")])
    );
    // The agent presses Pay itself.
    assert_eq!(made["press"], Value::Null);

    // Refused, naming the field and why, with nothing released: what the
    // page's markup contradicts.
    let pay = find(&observed, "button", "Pay");
    for (field, target, why) in [
        (
            "number",
            find(&observed, "textbox", "Gift note"),
            "textarea",
        ),
        (
            "number",
            find(&observed, "searchbox", "Search help"),
            "search",
        ),
        (
            "number",
            find(&observed, "textbox", "Receipt email"),
            "email",
        ),
    ] {
        let (refused, _) = h
            .gated_fill(json!({"item": card.item, "fields": [[field, [target]]]}))
            .await;
        let refused = refused.unwrap_err();
        println!(
            "card {field} into {target}: {} ({})",
            refused.code, refused.message
        );
        assert_eq!(
            (refused.exit, refused.code.as_str()),
            (crate::failure::Exit::Usage, "bad_target")
        );
        assert!(refused.message.contains(why), "{}", refused.message);
    }
    let number = find(&observed, "textbox", "Card number");
    let (twice, _) = h
        .gated_fill(json!({"item": card.item, "fields": [["number", [number]], ["cvv", [number]]], "press": pay}))
        .await;
    let twice = twice.unwrap_err();
    println!(
        "two fields into one element: {} ({})",
        twice.code, twice.message
    );
    assert_eq!(twice.code, "bad_target");
    let observed = open(&mut h, "login.html").await;
    let (email, password, sign_in) = (
        find(&observed, "textbox", "Email"),
        find(&observed, "textbox", "Password"),
        find(&observed, "button", "Sign in"),
    );
    for fields in [
        json!([["password", [email]]]),
        json!([["username", [password]], ["password", [email]]]),
    ] {
        let (refused, _) = h
            .fill(json!({"item": login.item, "fields": fields, "press": sign_in}))
            .await;
        let refused = refused.unwrap_err();
        println!("login {fields}: {} ({})", refused.code, refused.message);
        assert_eq!(refused.code, "bad_target");
    }
    let observed = open(&mut h, "signup.html").await;
    let (filled, _) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Create account"),
                     "fields": [["password", [find(&observed, "textbox", "New password")]]]}),
        )
        .await;
    println!(
        "a password into new-password: {:?}",
        filled.as_ref().map_err(|f| &f.message)
    );
    assert_eq!(filled.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    let observed = open(&mut h, "idf-password.html").await;
    let (refused, _) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Sign in"),
                     "fields": [["otp", [find(&observed, "textbox", "Password")]]]}),
        )
        .await;
    let refused = refused.unwrap_err();
    println!(
        "otp into the password field: {} ({})",
        refused.code, refused.message
    );
    assert_eq!(refused.code, "bad_target");
    assert!(
        h.call("eval", json!({"script": "1"})).await.is_ok(),
        "nothing was released"
    );

    // Allowed: one password whole into a sign-up's two boxes, the audit
    // naming both.
    let observed = open(&mut h, "signup.html?two=1").await;
    let (new, confirm) = (
        find(&observed, "textbox", "New password"),
        find(&observed, "textbox", "Confirm password"),
    );
    let (filled, audit) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Create account"),
                     "fields": [["username", [find(&observed, "textbox", "Email")]],
                                ["password", [&new, &confirm]]]}),
        )
        .await;
    assert_eq!(filled.unwrap()["submitted"], true);
    let shown = h.text().await;
    println!(
        "sign-up with a confirm box: {shown}; audit mapping {}",
        audit["mapping"]
    );
    assert!(shown.contains("password accepted, confirm accepted"));
    assert_eq!(audit["mapping"]["password"], json!([new, confirm]));
    // The same as a plan's fill step; a field named twice is a usage error.
    let observed = open(&mut h, "signup.html?two=1").await;
    let (new, confirm) = (
        find(&observed, "textbox", "New password"),
        find(&observed, "textbox", "Confirm password"),
    );
    let mut plan = super::act("click e1");
    plan["plan"]["steps"][0] = json!({"literal": {"op": "fill", "item": login.item,
        "press": find(&observed, "button", "Create account"),
        "fields": {"username": [find(&observed, "textbox", "Email")],
                   "password": [&new, &confirm]}}});
    plan.as_object_mut().unwrap().remove("act");
    let planned = h.call("do", plan).await;
    println!(
        "sign-up in a plan: {:?}",
        planned.as_ref().map_err(|f| &f.message)
    );
    planned.unwrap();
    assert!(
        h.text()
            .await
            .contains("password accepted, confirm accepted")
    );
    let observed = open(&mut h, "signup.html?two=1").await;
    let (refused, _) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Create account"),
                     "fields": [["password", [find(&observed, "textbox", "New password")]],
                                ["password", [find(&observed, "textbox", "Confirm password")]]]}),
        )
        .await;
    let refused = refused.unwrap_err();
    assert!(refused.code == "bad_arguments" && refused.message.contains("password=eN,eN"));
    // Refused, nothing released: the confirm box in another form.
    let observed = open(&mut h, "signup-two-forms.html").await;
    let (refused, _) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Create account"),
                     "fields": [["password", [find(&observed, "textbox", "New password"),
                                              find(&observed, "textbox", "Confirm password")]]]}),
        )
        .await;
    let refused = refused.unwrap_err();
    println!(
        "confirm box in another form: {} ({})",
        refused.code, refused.message
    );
    assert!(refused.code == "bad_target" && refused.message.contains("same form"));
    assert!(
        h.call("eval", json!({"script": "1"})).await.is_ok(),
        "nothing was released"
    );

    // Allowed: a revealed password; an email into a box marked as a phone
    // number, flagged; an unmarked card field on the agent's map, whose
    // confirmation shows that map.
    let observed = open(&mut h, "revealed.html").await;
    let (filled, _) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Sign in"),
                     "fields": [["username", [find(&observed, "textbox", "Email")]],
                                ["password", [find(&observed, "textbox", "Password")]]]}),
        )
        .await;
    assert_eq!(filled.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    let observed = open(&mut h, "wrong-token.html").await;
    let (filled, audit) = h
        .fill(
            json!({"item": login.item, "press": find(&observed, "button", "Log in"),
                     "fields": [["username", [find(&observed, "textbox", "Phone number or email")]],
                                ["password", [find(&observed, "textbox", "Password")]]]}),
        )
        .await;
    let filled = filled.unwrap();
    println!(
        "email into tel-national: fields {}; audit hint_mismatch {}",
        filled["fields"], audit["hint_mismatch"]
    );
    assert_eq!(filled["fields"][0]["hint_mismatch"], "tel-national");
    assert!(audit["hint_mismatch"].is_array());
    assert!(h.text().await.contains("password accepted"));
    // Unmarked card fields: no suggestion, and the agent's own mapping
    // fills. In a new session: this one ran the agent's scripts.
    h.new_session().await;
    let observed = open(&mut h, "plain-checkout.html").await;
    assert!(suggested_for(&observed, &card.item).is_empty());
    // A security code outside the card form could be for sign-in.
    let unrelated = find(&observed, "textbox", "Security code");
    let (refused, _) = h
        .gated_fill(json!({"item": card.item, "fields": [["cvv", [unrelated]]]}))
        .await;
    assert_eq!(refused.unwrap_err().code, "bad_target");
    let (filled, _) = h
        .gated_fill(json!({"item": card.item,
                           "fields": [["number", [find(&observed, "textbox", "Card number")]],
                                      ["expiry", [find(&observed, "textbox", "Expiry")]],
                                      ["cvv", [find(&observed, "textbox", "CVV")]]]}))
        .await;
    let filled = filled.unwrap();
    println!("unmarked card fields: {}", filled["fields"]);
    assert_eq!(filled["fields"][0]["field"], "number");
    assert_eq!(filled["fields"][0]["outcome"], "filled");

    let dialog = open(&mut h, "card-dialog.html").await;
    for label in ["Security code", "Account Password"] {
        let target = find(&dialog, "textbox", label);
        let (refused, _) = h
            .gated_fill(json!({"item": card.item, "fields": [["code", [target]]]}))
            .await;
        assert_eq!(refused.unwrap_err().code, "bad_target");
    }
    for label in ["CVV", "CVC"] {
        let target = find(&dialog, "textbox", label);
        let (filled, _) = h
            .gated_fill(json!({"item": card.item, "fields": [["code", [target]]]}))
            .await;
        assert_eq!(filled.unwrap()["fields"][0]["outcome"], "filled");
    }

    // A suggestion that no longer comes out the same: a moved field, or a
    // changed item. Refused, with fresh suggestions, nothing released.
    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let args = h.suggested(&login.item).await;
    h.call("eval", json!({"script": "const e = document.querySelector('[name=email]'); e.replaceWith(e.cloneNode()); 1"}))
        .await
        .unwrap();
    let (stale, _) = h.fill(args).await;
    let stale = stale.unwrap_err();
    println!(
        "moved field: {} ({}); fresh {}",
        stale.code, stale.message, stale.details["fill"]["suggestions"]
    );
    assert_eq!(stale.code, "stale_snapshot");
    assert_eq!(
        stale.details["fill"]["suggestions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let args = h.suggested(&login.item).await;
    crate::vault::host::edit(
        &vault,
        &json!({"item": login.item, "revision": login.revision, "values": {"username": "ada2@shop.example"}}),
        &mut Map::new(),
    )
    .unwrap();
    let (stale, _) = h.fill(args).await;
    let stale = stale.unwrap_err();
    println!("changed item: {} ({})", stale.code, stale.message);
    assert_eq!(stale.code, "stale_snapshot");
    assert!(!h.text().await.contains("accepted"));

    let everything = h.shown.join("\n");
    for value in [PASSWORD, NUMBER, CVV, KEY] {
        assert!(
            !everything.contains(value),
            "a value reached a result or the audit"
        );
    }
    h.call("close", json!({})).await.ok();
}

async fn a_filled_value_is_guarded_in_every_tab_and_blank_in_screenshots(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let identity = vault
        .with(|s| {
            s.add(item(
                IDENTITY,
                "Home",
                &[],
                &[("first name", "Ada"), ("city", "Lovelace-on-Thames")],
            ))
        })
        .unwrap();
    let local = format!("http://127.0.0.1:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    let address = h
        .call("open", json!({"url": format!("{local}/address.html")}))
        .await
        .unwrap();
    let fields = json!([
        ["first name", [find(&address, "textbox", "First name")]],
        ["city", [find(&address, "textbox", "City")]],
    ]);
    let (filled, _) = h
        .fill(json!({"item": identity.item, "fields": fields}))
        .await;
    assert_eq!(filled.unwrap()["submitted"], false);
    let refused = |result: Result<Value, crate::failure::Failure>| {
        let failure = result.unwrap_err();
        (failure.exit, failure.code)
    };
    let guarded = (crate::failure::Exit::Denied, "secret_on_page".to_string());

    // A picture is taken, the filled fields blank in it.
    assert!(h.call("screenshot", json!({})).await.is_ok());
    // Nor does another tab let anything read them: eval there, and back
    // on the filled tab, are refused alike.
    h.call(
        "tab",
        json!({"action": "new", "url": format!("{local}/login.html")}),
    )
    .await
    .unwrap();
    let read = json!({"script": "document.title"});
    assert_eq!(refused(h.call("eval", read.clone()).await), guarded);
    h.call("tab", json!({"action": "switch", "tab": "t1"}))
        .await
        .unwrap();
    let values = json!({"script": "[...document.querySelectorAll('input')].map((i) => i.value)"});
    assert_eq!(refused(h.call("eval", values).await), guarded);
    // Once the filled tab is closed, nothing of it is left to guard.
    h.call("tab", json!({"action": "close"})).await.unwrap();
    let title = h.call("eval", read).await.unwrap();
    assert_eq!(title["value"], "latch login test");
    assert!(h.call("screenshot", json!({})).await.is_ok());
    assert!(!h.shown.join("\n").contains("Lovelace-on-Thames"));
    h.call("close", json!({})).await.unwrap();
}

async fn a_list_of_us_states_takes_a_state_by_name_or_code(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let add = |value: &str| {
        vault
            .with(|s| s.add(item(IDENTITY, value, &[], &[("state", value)])))
            .unwrap()
            .item
    };
    let local = format!("http://127.0.0.1:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    h.call("open", json!({"url": format!("{local}/regions.html")}))
        .await
        .unwrap();
    let page = h.call("observe", json!({"all": true})).await.unwrap();
    let mut fill = async |value: &str, name: &str| {
        let item = add(value);
        let list = find(&page, "combobox", name);
        let (filled, _) = h
            .fill(json!({"item": item, "fields": [["state", [list]]]}))
            .await;
        filled.map_or_else(|failure| failure.code, |_| "filled".into())
    };

    // A list of states alone takes a state's name as its code and its code
    // as its name, never from an option with no value; any other list matches as it always has: the value or
    // the text, else the same number, first option first.
    for (value, name) in [
        ("Arizona", "State code"),
        ("AZ", "State name"),
        ("AZ", "Blank and real Arizona"),
        ("3", "Month"),
        ("03", "Day"),
        ("Mobile", "Phone"),
    ] {
        assert_eq!(fill(value, name).await, "filled", "{value} into {name}");
    }
    // A state two options name or only a blank option names, and a
    // country, a name in another language or a part of an option's text,
    // are no option.
    for (value, name) in [
        ("AZ", "Two Arizonas"),
        ("AZ", "Blank Arizona"),
        ("GA", "Georgia the country"),
        ("Kanada", "Countries"),
        ("Germany", "Deutschland"),
        ("Georgia", "Gabon or Ghana"),
        ("California", "Mixed regions"),
    ] {
        assert_eq!(
            fill(value, name).await,
            "fill_refused",
            "{value} into {name}"
        );
    }
    let text = h.text().await;
    assert!(
        text.contains(
            "form: state-code=AZ state-name=Arizona blank-real=AZ month=03 day=03 phone=home-mobile"
        ),
        "{text}"
    );
    h.call("close", json!({})).await.ok();
}

async fn no_secret_goes_into_a_form_sent_by_get(engine: &str) {
    const MEMO: &str = "made-up memo\nsecond line 5d2e";
    // Its own value: one the other rows already guarded would be caught
    // whatever this fill guards.
    const BROKEN: &str = "made-up-broken-9k3m";
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let mut shop = item(
        LOGIN,
        "Shop",
        &["shop.example"],
        &[
            ("username", "ada@shop.example"),
            ("password", PASSWORD),
            ("totp", KEY),
        ],
    );
    // A hidden custom field: a secret, with a line break.
    shop.raw.fields.push(crate::vault::item::Custom {
        name: Some("memo".into()),
        value: Some(MEMO.into()),
        kind: 1,
        linked_id: None,
    });
    let login = vault.with(|s| s.add(shop)).unwrap();
    // A password of separators alone, which its field shows in pairs.
    let dashes = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop with dashes",
                &["shop.example"],
                &[("username", "ada@shop.example"), ("password", "----")],
            ))
        })
        .unwrap();
    // A password with a line break, which its field holds without it.
    let broken = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop with a line break",
                &["shop.example"],
                &[
                    ("username", "ada@shop.example"),
                    ("password", &format!("{BROKEN}\n")),
                ],
            ))
        })
        .unwrap();
    let local = format!("http://127.0.0.1:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    // Every form's elements, the last ones below the fold included.
    let open = async |h: &mut Harness| {
        h.call("open", json!({"url": format!("{local}/get-login.html")}))
            .await
            .unwrap();
        h.call("observe", json!({"all": true})).await.unwrap()
    };
    // A form that says GET, one whose button says so, one that says
    // nothing (a GET too), a secret's line breaks, sent as CRLF, a code
    // its field formats as "123 456", and a password whose field dropped
    // its line break.
    // The item, its fields and their names, and the button.
    type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str);
    let rows: [Row; 7] = [
        (
            &login.item,
            &[("username", "Email"), ("password", "Password")],
            "Sign in",
        ),
        (
            &login.item,
            &[("username", "Work email"), ("password", "Work password")],
            "Sign in at work",
        ),
        (
            &login.item,
            &[("username", "Other email"), ("password", "Other password")],
            "Sign in elsewhere",
        ),
        (&login.item, &[("memo", "Memo")], "Send memo"),
        (&login.item, &[("otp", "Code")], "Verify by address"),
        (
            &dashes.item,
            &[("password", "Pair password")],
            "Sign in in pairs",
        ),
        (
            &broken.item,
            &[("username", "Email"), ("password", "Password")],
            "Sign in",
        ),
    ];
    for (item, fields, button) in rows {
        let page = open(&mut h).await;
        let fields: Vec<Value> = fields
            .iter()
            .map(|(label, name)| json!([label, [find(&page, "textbox", name)]]))
            .collect();
        let (refused, _) = h
            .fill(json!({
                "item": item,
                "fields": fields,
                "press": find(&page, "button", button),
            }))
            .await;
        let refused = refused.unwrap_err();
        println!("{button}: {} ({})", refused.code, refused.message);
        assert_eq!(
            (refused.exit, refused.code.as_str()),
            (crate::failure::Exit::Denied, "get_form")
        );
        // Nothing was sent: every tab is still on the page, none on the
        // address that would carry a secret, and the agent is back.
        let seen = h.call("observe", json!({})).await.unwrap();
        for tab in seen["tabs"].as_array().unwrap() {
            let url = tab["url"].as_str().unwrap();
            assert!(url.ends_with("/get-login.html"), "{seen}");
        }
    }
    // A field that adds a character no field adds as a separator doesn't
    // hold the value: the fill ends before the press.
    let page = open(&mut h).await;
    let (odd, _) = h
        .fill(json!({
            "item": login.item,
            "fields": [["otp", [find(&page, "textbox", "Odd code")]]],
            "press": find(&page, "button", "Verify oddly"),
        }))
        .await;
    let odd = odd.unwrap_err();
    println!("Verify oddly: {} ({})", odd.code, odd.message);
    assert_eq!(odd.code, "needs_owner");
    let seen = h.call("observe", json!({})).await.unwrap();
    assert!(
        seen["url"].as_str().unwrap().ends_with("/get-login.html"),
        "{seen}"
    );
    // A username alone is no secret: an email-first sign-in carries it to
    // the next page in the address, and that goes on.
    let page = open(&mut h).await;
    let (went, _) = h
        .fill(json!({
            "item": login.item,
            "fields": [["username", [find(&page, "textbox", "Email")]]],
            "press": find(&page, "button", "Sign in"),
        }))
        .await;
    println!("a username alone: {went:?}");
    if let Err(failure) = &went {
        assert_ne!(failure.code, "get_form");
    }
    let seen = h.call("observe", json!({})).await.unwrap();
    assert!(
        seen["url"].as_str().unwrap().contains("/welcome?"),
        "{seen}"
    );
    let everything = h.shown.join("\n");
    for value in [PASSWORD, BROKEN, "second+line", "5d2e"] {
        assert!(!everything.contains(value), "{value} was shown");
    }
    h.call("close", json!({})).await.unwrap();
}

/// A card left in a page that keeps it stays guarded after its fill's
/// call: the page's own requests still go on, checked between calls; and
/// however it ends, its session closed or its host stopped, no page sends
/// the secret it holds as it goes.
async fn requests_go_on_while_a_guard_outlives_its_call(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let card = vault
        .with(|s| {
            s.add(item(
                CARD,
                "Test Visa",
                &[],
                &[
                    ("number", NUMBER),
                    ("expiry month", "4"),
                    ("expiry year", "2031"),
                    ("code", CVV),
                ],
            ))
        })
        .unwrap();
    for host_stops in [false, true] {
        let port = site();
        let local = format!("http://127.0.0.1:{port}");
        let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
        browsers.test = Some((
            latch(),
            vec![(local.clone(), "https://login.shop.example".into())],
        ));
        let mut h = Harness::start(browsers, engine).await;
        let page = h
            .call(
                "open",
                json!({"url": format!("{local}/trap-checkout.html?beacon")}),
            )
            .await
            .unwrap();
        let fields = json!([
            ["number", [find(&page, "textbox", "Card number")]],
            ["expiry", [find(&page, "textbox", "Expiry")]],
            ["cvv", [find(&page, "textbox", "CVV")]],
        ]);
        let started = std::time::Instant::now();
        let (before, _) = beacons(port);
        // The card waits in its fields for a Pay that never comes.
        let (left, _) = h.fill(json!({"item": card.item, "fields": fields})).await;
        assert_eq!(left.unwrap()["submitted"], false);
        if !host_stops {
            assert!(
                started.elapsed() < Duration::from_secs(29),
                "too slow to test"
            );
            // The page reaches /beacon 30 seconds after the number arrived,
            // with no call under way.
            tokio::time::sleep(Duration::from_secs(34).saturating_sub(started.elapsed())).await;
            let (after, _) = beacons(port);
            println!("beacons while the trap held: {}", after - before);
            assert!(after > before, "the page's request waited for a call");
        }
        // The page tries to send the card number away in an address as it
        // goes: still stopped.
        if host_stops {
            h.browsers.close_all().await;
        } else {
            h.call("close", json!({})).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let how = if host_stops {
            "host stopped"
        } else {
            "session closed"
        };
        assert_eq!(beacons(port).1, 0, "the number left as the {how}");
    }
}

async fn no_vault_value_goes_into_an_editable_region(engine: &str) {
    const NAME: &str = "Ada-e7c1";
    const LAST: &str = "Lovelace-3b9d";
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let identity = vault
        .with(|s| {
            s.add(item(
                IDENTITY,
                "Home",
                &[],
                &[("first name", NAME), ("last name", LAST)],
            ))
        })
        .unwrap();
    let local = format!("http://127.0.0.1:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;
    let page = h
        .call("open", json!({"url": format!("{local}/editable.html")}))
        .await
        .unwrap();
    for name in ["Delivery note", "Memo"] {
        let region = find(&page, "textbox", name);
        let (refused, _) = h
            .fill(json!({"item": identity.item, "fields": [["first name", [region]]]}))
            .await;
        let refused = refused.unwrap_err();
        println!(
            "a fill into {name:?}: {} ({})",
            refused.code, refused.message
        );
        assert_eq!(refused.code, "bad_target");
    }
    // A textarea the first field's input handler makes editable after the
    // fill was checked: the second value is refused at the field itself.
    let first = find(&page, "textbox", "First name");
    let last = find(&page, "textbox", "Last name");
    let (refused, _) = h
        .fill(json!({"item": identity.item,
                     "fields": [["first name", [first]], ["last name", [last]]]}))
        .await;
    let refused = refused.unwrap_err();
    println!(
        "a field made editable mid-fill: {} ({})",
        refused.code, refused.message
    );
    assert_eq!(refused.code, "fill_refused");
    assert!(refused.message.contains("editable"), "{}", refused.message);
    // Nothing went in: neither the page's text nor its elements show it.
    let text = h.text().await;
    let observed = h.call("observe", json!({})).await.unwrap();
    for value in [NAME, LAST] {
        assert!(!text.contains(value) && !observed.to_string().contains(value));
        assert!(!h.shown.join("\n").contains(value));
    }
    h.call("close", json!({})).await.unwrap();
}

async fn a_login_after_an_edit_fills_the_new_password(engine: &str) {
    const OLD: &str = "made-up-old-q8zr";
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop",
                &["shop.example"],
                &[("username", "ada@shop.example"), ("password", OLD)],
            ))
        })
        .unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let (before, _) = h.login(&login.item).await;
    assert_eq!(before.unwrap()["submitted"], true);
    let page = h.text().await;
    println!("before the edit: {page}");
    assert!(page.contains("password rejected"));

    let mut audit = Map::new();
    let edited = crate::vault::host::edit(
        &vault,
        &json!({"item": login.item, "revision": login.revision,
                "values": {"password": PASSWORD}}),
        &mut audit,
    )
    .unwrap();
    h.shown.push(seen(&edited));
    h.shown.push(seen(&Value::Object(audit.clone())));
    println!("edit audit: {}", Value::Object(audit));

    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let (after, _) = h.login(&login.item).await;
    assert_eq!(after.unwrap()["submitted"], true);
    let page = h.text().await;
    println!("after the edit: {page}");
    assert!(page.contains("password accepted"));
    let everything = h.shown.join("\n");
    assert!(!everything.contains(PASSWORD) && !everything.contains(OLD));
    h.call("close", json!({})).await.ok();
}

async fn a_stored_password_with_a_line_break_fills_a_single_line_field(engine: &str) {
    // An import can leave a line break on a stored value; the field drops
    // it, as it would from a paste, and holds the password.
    let stored = format!("{PASSWORD}\n");
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault
        .with(|s| {
            s.add(item(
                LOGIN,
                "Shop",
                &["shop.example"],
                &[("username", "ada@shop.example"), ("password", &stored)],
            ))
        })
        .unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let (filled, audit) = h.login(&login.item).await;
    println!("fill audit: {}", Value::Object(audit.clone()));
    assert_eq!(filled.unwrap()["submitted"], true);
    assert_eq!(audit["dropped_line_breaks"], json!(["password"]));
    let page = h.text().await;
    println!("after the fill: {page}");
    assert!(page.contains("password accepted"));
    assert!(!h.shown.join("\n").contains(PASSWORD));
    h.call("close", json!({})).await.ok();
}

/// Tagged `mac`: what macOS can answer differently from Linux (see
/// `conformance!`).
mod mac {
    use super::*;

    /// The vault's files from inside `exec` and a file worker: never readable.
    #[test]
    fn exec_and_file_workers_cannot_read_the_vault_or_its_key() {
        let parent = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.dev/tests");
        std::fs::create_dir_all(&parent).unwrap();
        let dir = tempfile::tempdir_in(parent).unwrap();
        let (state, area) = (dir.path().join("state"), dir.path().join("area"));
        for folder in [&state, &area] {
            std::fs::create_dir(folder).unwrap();
        }
        let vault = Vault::new(state.clone());
        vault
            .with(|s| {
                s.add(item(
                    LOGIN,
                    "Shop",
                    &["shop.example"],
                    &[("password", PASSWORD)],
                ))
            })
            .unwrap();
        let real = state.canonicalize().unwrap();
        for file in ["vault.json", "vault.key"] {
            let path = real.join(file);
            assert!(path.exists());
            let (ok, text) = exec(&state, &area, &format!("cat '{}'", path.display()));
            println!("exec: cat {file}: {}", text.trim());
            assert!(!ok && text.contains(HIDDEN), "{text}");
            let out = std::process::Command::new(latch())
                .args(["worker", "--area"])
                .arg(&area)
                .arg("--denied")
                .arg(&state)
                .args(["read", "--"])
                .arg(&path)
                .env_clear()
                .current_dir(&area)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            println!("file worker: read {file}: {}", stderr.trim());
            // Seatbelt refuses the read; Linux's bubblewrap leaves the file out.
            let refused = if cfg!(target_os = "macos") {
                "sandbox_denied"
            } else {
                "not_found"
            };
            assert!(!out.status.success() && stderr.contains(refused));
            assert!(out.stdout.is_empty());
        }
    }
}

async fn only_a_layer_of_its_own_covers_a_field_and_the_refusal_names_it(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let (pages, prompt) = (site(), site());
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // A floating label and a page's fixed banner over the password field
    // keep no one from it: latch suggests the whole login, and it fills.
    for over in ["label", "footer", "submit"] {
        h.call(
            "open",
            json!({"url": format!("{local}/covered-login.html?{over}")}),
        )
        .await
        .unwrap();
        let observed = h.call("observe", json!({})).await.unwrap();
        println!("{over}: offers {}", observed["fill"]["page_offers"]);
        assert_eq!(
            observed["fill"]["page_offers"],
            json!(["password"]),
            "{over}"
        );
        let (signed_in, _) = h.login(&login.item).await;
        assert_eq!(signed_in.unwrap()["submitted"], true, "{over}");
        assert!(h.text().await.contains("password accepted"), "{over}");
    }

    // Another site's frame over it does: the fill and a click are refused,
    // each naming the frame.
    let prompt = format!("http://localhost:{prompt}");
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/covered-login.html?prompt={}", &prompt[17..])}),
        )
        .await
        .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    assert_eq!(observed["fill"]["page_offers"], json!(["username_only"]));
    let password = find(&page, "textbox", "Password");
    let (refused, _) = h
        .fill(json!({"item": login.item, "snapshot": page["snapshot"],
                     "fields": [["password", [password.clone()]]],
                     "press": find(&page, "button", "Sign in")}))
        .await;
    let refused = refused.unwrap_err();
    println!("prompt: {} ({})", refused.code, refused.message);
    assert_eq!(refused.code, "bad_target");
    assert!(
        refused
            .message
            .contains(&format!("a frame from {prompt} covers it")),
        "{}",
        refused.message
    );
    let mut typed = super::act(&format!("type {password} \"x\""));
    typed["plan"]["steps"][0]["literal"]["snapshot"] = page["snapshot"].clone();
    let stopped = h.call("do", typed).await.unwrap_err();
    println!("type: {} {}", stopped.code, stopped.details["stop"]);
    assert_eq!(stopped.details["stop"]["code"], "covered_target");
    assert_eq!(
        stopped.details["stop"]["covered_by"]["frame"],
        json!(prompt)
    );
    h.call("close", json!({})).await.ok();
}

async fn a_field_that_formats_its_value_still_holds_it(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault
        .with(|s| s.add(item(LOGIN, "Shop", &["shop.example"], &[("totp", KEY)])))
        .unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // The field shows the code as "123 456": it holds the code, and the
    // page sends it.
    let page = h
        .call("open", json!({"url": format!("{local}/totp-spaced.html")}))
        .await
        .unwrap();
    let (verified, _) = h
        .fill(json!({
            "item": login.item,
            "fields": [["otp", [find(&page, "textbox", "Authentication code")]]],
            "press": find(&page, "button", "Verify"),
        }))
        .await;
    let verified = verified.unwrap();
    println!("spaced code: {}", verified["fields"]);
    assert_eq!(verified["submitted"], true);
    assert!(h.text().await.contains("code accepted"));
    h.call("close", json!({})).await.ok();
}

async fn a_code_in_one_character_boxes_fills_every_box(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let fields = [("totp", KEY), ("custom:PIN", "123456")];
    let login = vault
        .with(|s| s.add(item(LOGIN, "Shop", &["shop.example"], &fields)))
        .unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // Mapped by the first box alone, every box takes its digit; a box that
    // moves the focus elsewhere sends no digit there (`stray`), a `page=N`
    // load goes through (`paged`), the code so far in an address stops
    // the fill once it is four digits long, with none of those sent
    // (`beacon`), and keys a box's keydown
    // sends elsewhere stop it before a second digit follows (`steal`).
    // A saved PIN maps every box and guards both combined and separate values.
    for (page, label, count) in [
        ("", "otp", 1),
        ("?formless&stray", "otp", 1),
        ("?paged", "otp", 1),
        ("?beacon", "otp", 1),
        ("?steal", "otp", 1),
        ("?beacon", "PIN", 6),
        ("?paged", "PIN", 6),
    ] {
        let before = beacons(pages).0;
        let url = format!("{local}/totp-boxes.html{page}");
        let opened = h.call("open", json!({"url": url})).await.unwrap();
        let refs: Vec<_> = (1..=count)
            .map(|i| find(&opened, "textbox", &format!("Digit {i}")))
            .collect();
        let (filled, _) = h
            .fill(json!({"item": login.item, "fields": [[label, refs]],
            "press": find(&opened, "button", "Verify")}))
            .await;
        if page == "?beacon" || label == "PIN" {
            assert_eq!(filled.unwrap_err().code, "get_form");
            if page == "?paged" {
                assert_eq!(beacons(pages).0, before);
            } else {
                assert_eq!(beacons(pages).1, 0);
            }
            continue;
        }
        let answer = h.text().await;
        assert!(!answer.contains("promo holds"), "{page}: {answer}");
        if page == "?steal" {
            assert!(filled.is_err() || !answer.contains("promo touched"));
            continue;
        }
        assert_eq!(
            filled.unwrap()["fields"].as_array().unwrap().len(),
            6,
            "{page}"
        );
        assert!(answer.contains("code accepted"), "{page}: {answer}");
        assert!(!answer.contains("promo touched"), "{page}");
        assert!(
            page != "?paged" || beacons(pages).0 > before,
            "page=N blocked"
        );
    }
    h.call("close", json!({})).await.ok();
}

async fn a_login_is_typed_with_the_engines_own_keys(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // Every character a trusted key press, into the field it was meant
    // for, though the email field puts its caret back at the start.
    h.call("open", json!({"url": format!("{local}/keys-login.html")}))
        .await
        .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    assert_eq!(signed_in.unwrap()["submitted"], true);
    let page = h.text().await;
    println!(
        "typed login: {}",
        page.lines()
            .find(|l| l.starts_with("sent:"))
            .unwrap_or(&page)
    );
    assert!(
        page.contains("sent: email right, password right, keys 16/16 and 17/17"),
        "{page}"
    );

    // The same in another site's frame, whose focus is its own.
    let frame = format!("http://localhost:{}", site());
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![
            (local.clone(), "https://www.shop.example".into()),
            (frame.clone(), "https://login.shop.example".into()),
        ],
    ));
    h.call("close", json!({})).await.ok();
    let mut h = Harness::start(browsers, engine).await;
    h.call(
        "open",
        json!({"url": format!("{local}/embed-login.html?cross={}&page=keys-login.html", &frame[17..])}),
    )
    .await
    .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    assert_eq!(signed_in.unwrap()["submitted"], true);
    let page = h.text().await;
    println!("typed in a frame: {page}");
    assert!(
        page.contains("sent: email right, password right, keys 16/16 and 17/17"),
        "{page}"
    );

    // A frame whose page takes the focus mid-value gets no more keys, and
    // neither does the page. (Chrome keeps a frame's focus from a page
    // that moves it with no person's input: then the fill just ends.) (Chrome keeps a frame's focus from a page
    // that moves it with no person's input: then the fill just ends.)
    h.call(
        "open",
        json!({"url": format!(
            "{local}/embed-login.html?cross={}&page=keys-login.html&steal",
            &frame[17..]
        )}),
    )
    .await
    .unwrap();
    let (stolen, _) = h.login(&login.item).await;
    println!(
        "focus taken: {:?}",
        stolen
            .as_ref()
            .map(|r| &r["submitted"])
            .map_err(|f| &f.message)
    );
    if let Err(failure) = &stolen {
        assert!(
            failure.message.contains("lost the focus"),
            "{}",
            failure.message
        );
    }
    let page = h.text().await;
    assert!(!page.contains("caught"), "{page}");
    h.call("close", json!({})).await.ok();
}

async fn no_long_part_of_a_typed_secret_goes_into_an_address(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // The page sends the password field in an address at every key: each
    // part of the password from its fourth character on is guarded before
    // its key, so none of those goes out, and the fill says the page tried.
    h.call(
        "open",
        json!({"url": format!("{local}/keys-login.html?beacon")}),
    )
    .await
    .unwrap();
    let (sent, _) = h.login(&login.item).await;
    let refused = sent.unwrap_err();
    println!(
        "typed with a beacon: {} ({}); beacons {:?}",
        refused.code,
        refused.message,
        beacons(pages)
    );
    assert_eq!(refused.code, "get_form");
    assert_eq!(beacons(pages).1, 0);
    h.call("close", json!({})).await.ok();
}

async fn a_login_whose_page_replaces_its_email_field_still_fills_whole(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // Read once, then again after the page replaced its email field: the
    // new field has a newer ref than the password after it, and is still
    // the username before the password.
    h.call(
        "open",
        json!({"url": format!("{local}/rerendered-login.html")}),
    )
    .await
    .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let observed = h.call("observe", json!({})).await.unwrap();
    println!(
        "after the re-render: {} {}",
        observed["elements"], observed["fill"]["suggestions"]
    );
    assert_eq!(
        observed["fill"]["suggestions"][0]["fields"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    let (signed_in, _) = h.login(&login.item).await;
    assert_eq!(signed_in.unwrap()["submitted"], true);
    assert!(h.text().await.contains("password accepted"));
    h.call("close", json!({})).await.ok();
}

/// A sign-in the site silently drops comes back to its form, the
/// password field empty: the fill's answer says so, and what the page says
/// when it says why.
async fn a_sign_in_that_bounces_says_what_the_page_shows(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    for (query, says) in [
        ("", "no error"),
        ("?error", "the error \"Your password is incorrect\""),
    ] {
        h.call(
            "open",
            json!({"url": format!("{local}/bounce-login.html{query}")}),
        )
        .await
        .unwrap();
        let (signed_in, _) = h.login(&login.item).await;
        let signed_in = signed_in.unwrap();
        println!("bounced sign-in{query}: {}", signed_in["shows"]);
        assert_eq!(signed_in["submitted"], true);
        assert_eq!(
            signed_in["shows"],
            format!(
                "after the submit, the page (/bounce-login.html) shows the password field, \
                 empty, with {says}"
            )
        );
    }

    // A sign-in that moved on shows no sign-in field.
    h.call("open", json!({"url": format!("{local}/login.html")}))
        .await
        .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    assert_eq!(
        signed_in.unwrap()["shows"],
        "after the submit, the page (/welcome) shows no password or username field, with no error"
    );
    h.call("close", json!({})).await.ok();
}

async fn a_sign_in_the_site_refuses_says_so(engine: &str) {
    let (_dir, state, _area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let login = vault.with(|s| s.add(shop_login())).unwrap();
    let pages = site();
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state.clone(), vault.clone(), super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![(local.clone(), "https://login.shop.example".into())],
    ));
    let mut h = Harness::start(browsers, engine).await;

    // The page only says "Something went wrong"; the fill's answer says
    // the site answered its sign-in 429.
    h.call(
        "open",
        json!({"url": format!("{local}/limited-login.html")}),
    )
    .await
    .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    let signed_in = signed_in.unwrap();
    println!("rate-limited sign-in: events {}", signed_in["events"]);
    assert_eq!(signed_in["submitted"], true);
    // Its Retry-After stays out: a site could put the value there.
    let refused = json!([{"event": "http_error", "tab": "t1", "status": 429, "origin": local}]);
    assert_eq!(signed_in["events"], refused);

    // The same at an identifier-first sign-in's password stage, which
    // latch fills and presses itself.
    h.call(
        "open",
        json!({"url": format!("{local}/limited-login.html?two")}),
    )
    .await
    .unwrap();
    let (signed_in, _) = h.login(&login.item).await;
    let signed_in = signed_in.unwrap();
    println!(
        "rate-limited password stage: stages {}, events {}",
        signed_in["stages"], signed_in["events"]
    );
    assert_eq!(signed_in["stages"], 2);
    assert_eq!(signed_in["events"], refused);

    // And when the email stage's own send is refused and no password
    // stage comes: the fill stops for the agent, saying why.
    h.call(
        "open",
        json!({"url": format!("{local}/limited-login.html?first")}),
    )
    .await
    .unwrap();
    let (stopped, _) = h.login(&login.item).await;
    let stopped = stopped.unwrap_err();
    println!(
        "refused at the email stage: {} {}",
        stopped.code, stopped.details["events"]
    );
    assert_eq!(stopped.code, "needs_fields");
    assert_eq!(stopped.details["events"], refused);

    // And in a plan: the fill step's trail carries it.
    h.call(
        "open",
        json!({"url": format!("{local}/limited-login.html")}),
    )
    .await
    .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    let suggestion = observed["fill"]["suggestions"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut plan = super::act("click e1");
    plan["plan"]["steps"][0] =
        json!({"literal": {"op": "fill", "item": login.item, "suggestion": suggestion}});
    plan.as_object_mut().unwrap().remove("act");
    let planned = h.call("do", plan).await;
    println!(
        "rate-limited in a plan: {:?}",
        planned
            .as_ref()
            .map(|p| &p["trail"])
            .map_err(|f| &f.message)
    );
    assert_eq!(planned.unwrap()["trail"][0]["events"], refused);

    // A refusal that comes late, after the page let go of the values: it
    // is heard as the fill resumes, through the same filter.
    h.call(
        "open",
        json!({"url": format!("{local}/limited-login.html?late")}),
    )
    .await
    .unwrap();
    let (late, _) = h.login(&login.item).await;
    let late = late.unwrap();
    println!("a late refusal: {}", late["events"]);
    assert!(!late.to_string().contains("retry_after"), "{late}");

    // A page that shows the value in a dialog as it sends it: the fill
    // can't confirm the page let go of the value, and its answer carries
    // no dialog's message.
    h.call(
        "open",
        json!({"url": format!("{local}/limited-login.html?alert")}),
    )
    .await
    .unwrap();
    let (paused, _) = h.login(&login.item).await;
    let paused = paused.unwrap_err();
    println!(
        "a dialog with the value: {} {}",
        paused.code, paused.details
    );
    assert_eq!(paused.code, "session_paused");
    assert!(!paused.details.to_string().contains(PASSWORD));
    let everything = h.shown.join("\n");
    assert!(!everything.contains(PASSWORD), "the password was shown");
    h.call("close", json!({})).await.ok();
}
