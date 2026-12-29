//! What a fill may use on a page, and where a value may go: the page's
//! offers, latch's suggested mappings, and the checks every mapping passes
//! before a value leaves the vault. Pure: the worker reads each element's
//! hints (`__latch.controls`), and this decides.
//!
//! Suggestions use standard evidence: `autocomplete` tokens (with their
//! section, `shipping`/`billing` and contact qualifiers parsed off),
//! native input types, the page's forms and their submit buttons. A masked
//! code named beside a card number also rules out a login and allows an
//! explicit card-code mapping.
//!
//! - **Offers:** `password`, `username_only`, `code`, `passkey`, `card`,
//!   `address`.
//! - **Suggestions:** a login per form (the password field and the single
//!   text or email field before it; a lone `username` field; a password
//!   field alone), a card across the page, an identity per form. None on a
//!   registration-like form, none for `otp`, none where the map would be
//!   ambiguous or incomplete. A login uses its form's single
//!   submit button or a unique sign-in name; a card's and an identity's have none, the
//!   page's button being the agent's own click.
//! - **Checks:** what the page's own markup contradicts is refused; a weak
//!   mismatch is let through and flagged.

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::state::to_hex;
use crate::vault::item::Meta;

/// The field names of the HTML autofill grammar.
const FIELD_NAMES: [&str; 53] = [
    "name",
    "honorific-prefix",
    "given-name",
    "additional-name",
    "family-name",
    "honorific-suffix",
    "nickname",
    "username",
    "new-password",
    "current-password",
    "one-time-code",
    "organization-title",
    "organization",
    "street-address",
    "address-line1",
    "address-line2",
    "address-line3",
    "address-level4",
    "address-level3",
    "address-level2",
    "address-level1",
    "country",
    "country-name",
    "postal-code",
    "cc-name",
    "cc-given-name",
    "cc-additional-name",
    "cc-family-name",
    "cc-number",
    "cc-exp",
    "cc-exp-month",
    "cc-exp-year",
    "cc-csc",
    "cc-type",
    "transaction-currency",
    "transaction-amount",
    "language",
    "bday",
    "bday-day",
    "bday-month",
    "bday-year",
    "sex",
    "url",
    "photo",
    "tel",
    "tel-country-code",
    "tel-national",
    "tel-area-code",
    "tel-local",
    "tel-extension",
    "email",
    "impp",
    "fax",
];

/// A card's item fields by token.
const CARD_TOKENS: [(&str, &str); 7] = [
    ("cc-number", "number"),
    ("cc-csc", "code"),
    ("cc-exp", "expiry"),
    ("cc-exp-month", "expiry month"),
    ("cc-exp-year", "expiry year"),
    ("cc-name", "cardholder name"),
    ("cc-type", "brand"),
];

/// An identity's item fields by token.
const IDENTITY_TOKENS: [(&str, &str); 17] = [
    ("honorific-prefix", "title"),
    ("given-name", "first name"),
    ("additional-name", "middle name"),
    ("family-name", "last name"),
    ("name", "full name"),
    ("organization", "company"),
    ("email", "email"),
    ("tel", "phone"),
    ("address-line1", "address1"),
    ("address-line2", "address2"),
    ("address-line3", "address3"),
    ("address-level2", "city"),
    ("address-level1", "state"),
    ("postal-code", "postal code"),
    ("country", "country"),
    ("country-name", "country"),
    ("bday", "date of birth"),
];

/// Which card fields the page requests by token or a recognized masked code.
pub fn card_asks(controls: &[Control]) -> Vec<&'static str> {
    let mut asked = Vec::new();
    for control in controls.iter().filter(|c| c.eligible()) {
        let token = control.token().or_else(|| control.masked_card_secret());
        asked.extend_from_slice(match token {
            Some("cc-number") => &["number"],
            Some("cc-csc") => &["code"],
            Some("cc-exp") => &["expiry month", "expiry year"],
            Some("cc-exp-month") => &["expiry month"],
            Some("cc-exp-year") => &["expiry year"],
            _ => &[],
        });
    }
    asked
}

/// Input types a value never goes into.
const NOT_FIELDS: [&str; 9] = [
    "checkbox", "radio", "button", "submit", "reset", "image", "file", "hidden", "range",
];

/// What an `autocomplete` attribute says, by the autofill grammar: its
/// field name (none for `on`, `off` or anything invalid), and whether it
/// ends in `webauthn`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hint {
    pub field: Option<String>,
    pub webauthn: bool,
}

pub fn hint(raw: &str) -> Hint {
    let mut tokens: Vec<String> = raw
        .split_ascii_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let webauthn = tokens.last().is_some_and(|t| t == "webauthn");
    if webauthn {
        tokens.pop();
    }
    if tokens.first().is_some_and(|t| t.starts_with("section-")) {
        tokens.remove(0);
    }
    if tokens
        .first()
        .is_some_and(|t| t == "shipping" || t == "billing")
    {
        tokens.remove(0);
    }
    let contact = ["home", "work", "mobile", "fax", "pager"];
    if tokens.len() == 2 && contact.contains(&tokens[0].as_str()) {
        tokens.remove(0);
    }
    let field = match tokens.as_slice() {
        [one] if FIELD_NAMES.contains(&one.as_str()) => Some(one.clone()),
        _ => None,
    };
    Hint { field, webauthn }
}

/// A field name can stand in for a missing token, never a conflicting one.
fn autofill(field: &Value) -> Hint {
    let raw = field["autocomplete"].as_str().unwrap_or_default();
    match raw.trim_ascii().to_ascii_lowercase().as_str() {
        "" | "on" | "off" => hint(field["named"].as_str().unwrap_or_default()),
        _ => hint(raw),
    }
}

fn card_input(kind: &str) -> bool {
    matches!(kind, "text" | "tel" | "number")
}

fn follows_number(found: &Value) -> bool {
    for field in found["before_code"].as_array().into_iter().flatten() {
        match autofill(field).field.as_deref() {
            Some("cc-exp" | "cc-exp-month" | "cc-exp-year") => continue,
            Some("cc-number") if field["type"] == "password" => {
                let raw = field["autocomplete"].as_str().unwrap_or_default();
                return hint(raw).field.as_deref() == Some("cc-number");
            }
            Some("cc-number") => return card_input(field["type"].as_str().unwrap_or_default()),
            _ => return false,
        }
    }
    false
}

/// One element of a snapshot, as a fill sees it.
#[derive(Debug, Clone, Default)]
pub struct Control {
    pub reference: String,
    /// The frame it is in, and that frame's effective origin.
    pub frame: String,
    pub origin: String,
    /// `input`, `textarea`, `select`, `editable` (contenteditable), or the
    /// tag of anything else.
    pub tag: String,
    /// An input's type, lowercased (`text` when unset).
    pub kind: String,
    pub hint: Hint,
    beside_number: bool,
    missing_password: bool,
    /// Its form, within its frame; none outside a form.
    pub form: Option<String>,
    /// A submit control, including a button outside a form.
    pub submit: bool,
    /// A button or link, for the page's alternatives.
    pub clickable: bool,
    pub role: String,
    pub name: String,
    /// The characters it takes at most, when the page limits them.
    pub max_length: Option<u64>,
    /// Why a value can't go into it now: hidden (`aria-hidden`, inert, not
    /// rendered), disabled, read-only or covered. None when it can.
    pub unusable: Option<String>,
}

impl Control {
    /// From the worker's report of one element.
    pub fn of(found: &Value) -> Control {
        let text = |key: &str| found[key].as_str().unwrap_or_default().to_string();
        let form = found["form"]
            .as_i64()
            .filter(|f| *f >= 0)
            .map(|f| format!("{}#{f}", text("frame")));
        let unusable = if found["hidden"] == true {
            Some("it is hidden from the page's readers (hidden, aria-hidden or inert)".into())
        } else if found["disabled"] == true {
            Some("it is disabled".into())
        } else if found["readonly"] == true {
            Some("it is read-only".into())
        } else if found["covered"] == true {
            Some(match found.get("cover") {
                Some(cover) => format!("{} covers it", super::core::covering(cover)),
                None => "something covers it".into(),
            })
        } else {
            None
        };
        Control {
            reference: text("ref"),
            frame: text("frame"),
            origin: text("origin"),
            tag: text("tag"),
            kind: text("type"),
            hint: autofill(found),
            beside_number: follows_number(found),
            missing_password: found["missing_password"] == true,
            form,
            submit: found["submit"] == true,
            clickable: found["clickable"] == true,
            role: text("role"),
            name: text("name"),
            max_length: found["max_length"].as_u64(),
            unusable,
        }
    }

    /// An element a value could go into at all: a text-like input, a
    /// textarea or a dropdown. Never an editable region: its text is its
    /// name and the page's text, which latch shows the agent.
    pub fn takes_value(&self) -> bool {
        match self.tag.as_str() {
            "input" => !NOT_FIELDS.contains(&self.kind.as_str()),
            "textarea" | "select" => true,
            _ => false,
        }
    }

    fn eligible(&self) -> bool {
        self.takes_value() && self.unusable.is_none()
    }

    pub fn password(&self) -> bool {
        self.tag == "input" && self.kind == "password"
    }

    fn masked_card_secret(&self) -> Option<&str> {
        if !self.password() {
            return None;
        }
        match self.token() {
            Some(token @ ("cc-number" | "cc-csc")) => Some(token),
            None if self.beside_number => Some("cc-csc"),
            _ => None,
        }
    }

    fn token(&self) -> Option<&str> {
        self.hint.field.as_deref()
    }

    /// The group a login or identity suggestion is made in: its form, else
    /// its frame's document.
    pub(super) fn group(&self) -> String {
        self.form
            .clone()
            .unwrap_or_else(|| format!("{}#doc", self.frame))
    }
}

/// What the page asks for, excluding checkout forms from sign-in.
pub fn offers(controls: &[Control]) -> Vec<&'static str> {
    let fields: Vec<&Control> = controls.iter().filter(|c| c.eligible()).collect();
    let token =
        |wanted: &dyn Fn(&str) -> bool| fields.iter().any(|c| c.token().is_some_and(wanted));
    let password = fields
        .iter()
        .any(|c| c.password() && login_form(controls, &c.group()));
    let username = fields
        .iter()
        .any(|c| c.token() == Some("username") && login_form(controls, &c.group()));
    let mut offers = Vec::new();
    if password {
        offers.push("password");
    }
    if username && !password {
        offers.push("username_only");
    }
    if token(&|t| t == "one-time-code") {
        offers.push("code");
    }
    if fields.iter().any(|c| c.hint.webauthn) {
        offers.push("passkey");
    }
    if token(&|t| t.starts_with("cc-")) {
        offers.push("card");
    }
    if token(&|t| {
        t.starts_with("address-")
            || matches!(
                t,
                "street-address" | "postal-code" | "country" | "country-name"
            )
    }) {
        offers.push("address");
    }
    offers
}

/// A code stage: a `one-time-code` field.
pub fn code_stage(offers: &[&str]) -> bool {
    offers.contains(&"code")
}

/// A passkey stage: a `webauthn` token, and neither a password field nor a
/// `username` token (a `username webauthn` field is an identifier stage).
pub fn passkey_stage(offers: &[&str]) -> bool {
    offers.contains(&"passkey")
        && !offers.contains(&"password")
        && !offers.contains(&"username_only")
}

/// The page shows sign-in fields: a password field, or an identifier stage.
pub fn sign_in(offers: &[&str]) -> bool {
    offers.contains(&"password") || offers.contains(&"username_only")
}

/// A mapping latch built from the page's hints.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    pub id: String,
    pub item: String,
    pub revision: u64,
    pub snapshot: String,
    /// Item field and the refs it goes into, in order.
    pub fields: Vec<(String, Vec<String>)>,
    pub press: Option<String>,
    /// Why each ref was chosen.
    pub evidence: Vec<(String, String)>,
    /// The origin of each frame a value would go into.
    pub frames: Vec<String>,
}

impl Suggestion {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "item": self.item,
            "revision": self.revision,
            "snapshot": self.snapshot,
            "fields": self.fields.iter().map(|(f, refs)| (f.clone(), json!(refs))).collect::<serde_json::Map<_, _>>(),
            "press": self.press,
            "evidence": self.evidence.iter().map(|(r, why)| (r.clone(), json!(why))).collect::<serde_json::Map<_, _>>(),
            "frames": self.frames,
        })
    }
}

/// Whether an item field is secret: the login's password and code, and any
/// field the vault marks hidden. A field it does not list counts as secret.
pub fn secret_field(item: &Meta, label: &str) -> bool {
    if item.kind == "login" && matches!(label, "password" | "otp") {
        return true;
    }
    item.fields
        .iter()
        .find(|f| f.label == label)
        .is_none_or(|f| f.hidden)
}

fn holds(item: &Meta, label: &str) -> bool {
    if item.kind == "login" && label == "otp" {
        return item.totp;
    }
    item.fields.iter().any(|f| f.label == label)
}

/// latch's suggestions for `item` on snapshot `snapshot`'s `controls`.
pub fn suggest(item: &Meta, snapshot: &str, controls: &[Control]) -> Vec<Suggestion> {
    let mut made = Vec::new();
    match item.kind {
        "login" => {
            for group in groups(controls) {
                if let Some((fields, evidence)) = login_map(item, controls, &group) {
                    made.push(build(
                        item,
                        snapshot,
                        controls,
                        fields,
                        evidence,
                        press_of(controls, &group),
                    ));
                }
            }
        }
        "card" => {
            if let Some((fields, evidence)) = token_map(item, controls, &CARD_TOKENS, None)
                && fields.iter().any(|(label, _)| label == "number")
                && (holds(item, "code") || !card_asks(controls).contains(&"code"))
            {
                // The agent presses Pay itself, as a click of its own.
                made.push(build(item, snapshot, controls, fields, evidence, None));
            }
        }
        "identity" => {
            for group in groups(controls) {
                if let Some((fields, evidence)) =
                    token_map(item, controls, &IDENTITY_TOKENS, Some(&group))
                {
                    // The agent submits the form itself, as a click of its own.
                    made.push(build(item, snapshot, controls, fields, evidence, None));
                }
            }
        }
        _ => {}
    }
    made
}

type Mapped = (Vec<(String, Vec<String>)>, Vec<(String, String)>);

/// Every form (or formless document) that holds a field, in page order.
fn groups(controls: &[Control]) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    for control in controls.iter().filter(|c| c.eligible()) {
        let group = control.group();
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    groups
}

/// Both automatic login paths need the whole password stage. A disabled
/// or read-only masked card field still identifies a checkout.
pub(super) fn login_form(controls: &[Control], group: &str) -> bool {
    !controls.iter().any(|c| {
        (c.missing_password
            || c.masked_card_secret().is_some()
            || c.token() == Some("new-password"))
            && c.group() == group
    })
}

/// A login in one form: the password field and the single text or email
/// field before it (a `username` token first); a lone `username` field; or
/// a password field alone. None on a registration or masked card form.
fn login_map(item: &Meta, controls: &[Control], group: &str) -> Option<Mapped> {
    let fields: Vec<&Control> = controls
        .iter()
        .filter(|c| c.eligible() && c.group() == group)
        .collect();
    if !login_form(controls, group) {
        return None;
    }
    let passwords: Vec<&&Control> = fields.iter().filter(|c| c.password()).collect();
    let usernames: Vec<&&Control> = fields
        .iter()
        .filter(|c| c.token() == Some("username") && !c.password())
        .collect();
    let mut map = Vec::new();
    let mut evidence = Vec::new();
    match passwords.as_slice() {
        [] => {
            let [user] = usernames.as_slice() else {
                return None;
            };
            map.push(("username".to_string(), vec![user.reference.clone()]));
            evidence.push((user.reference.clone(), "autocomplete=username".to_string()));
        }
        [password] => {
            let at = fields
                .iter()
                .position(|c| c.reference == password.reference)?;
            let before: Vec<&&Control> = fields[..at]
                .iter()
                .filter(|c| {
                    c.tag == "input"
                        && matches!(c.kind.as_str(), "text" | "email" | "tel")
                        && !c.token().is_some_and(|t| {
                            t.starts_with("cc-") || matches!(t, "one-time-code" | "new-password")
                        })
                })
                .collect();
            let user = match usernames.as_slice() {
                [user] => Some((*user, "autocomplete=username")),
                [] => match before.as_slice() {
                    [] => None,
                    [user] => Some((*user, "the text field before the password")),
                    _ => return None,
                },
                _ => return None,
            };
            if let Some((user, why)) = user {
                if !holds(item, "username") {
                    return None;
                }
                map.push(("username".to_string(), vec![user.reference.clone()]));
                evidence.push((user.reference.clone(), why.to_string()));
            }
            map.push(("password".to_string(), vec![password.reference.clone()]));
            let why = if password.token() == Some("current-password") {
                "autocomplete=current-password"
            } else {
                "type=password"
            };
            evidence.push((password.reference.clone(), why.to_string()));
        }
        // Two password fields: a registration or a password change.
        _ => return None,
    }
    if map.iter().any(|(label, _)| !holds(item, label)) {
        return None;
    }
    Some((map, evidence))
}

/// Fields by token: every eligible field whose token names an item field,
/// in `group` (or across the page), each token at most once and each item
/// field the item holds. None when a token repeats or the item lacks one.
fn token_map(
    item: &Meta,
    controls: &[Control],
    tokens: &[(&str, &str)],
    group: Option<&str>,
) -> Option<Mapped> {
    let mut map: Vec<(String, Vec<String>)> = Vec::new();
    let mut evidence = Vec::new();
    for control in controls
        .iter()
        .filter(|c| c.eligible() && group.is_none_or(|g| c.group() == g))
    {
        let Some(token) = control.token() else {
            continue;
        };
        let Some((_, label)) = tokens.iter().find(|(t, _)| *t == token) else {
            continue;
        };
        if map.iter().any(|(l, _)| l == label) || !holds(item, label) {
            return None;
        }
        map.push((label.to_string(), vec![control.reference.clone()]));
        evidence.push((control.reference.clone(), format!("autocomplete={token}")));
    }
    (!map.is_empty()).then_some((map, evidence))
}

/// Outside a form even an unrelated button defaults to type=submit.
/// Require a unique sign-in name there and when a form has several submits.
fn press_of(controls: &[Control], group: &str) -> Option<String> {
    let mut submits: Vec<_> = controls
        .iter()
        .filter(|c| c.submit && c.unusable.is_none() && c.group() == group)
        .collect();
    if let [one] = submits.as_slice()
        && one.form.is_some()
    {
        return Some(one.reference.clone());
    }
    submits.retain(|c| {
        matches!(
            c.name.trim().to_ascii_lowercase().as_str(),
            "log in" | "login" | "sign in"
        )
    });
    match submits.as_slice() {
        [one] => Some(one.reference.clone()),
        _ => None,
    }
}

fn build(
    item: &Meta,
    snapshot: &str,
    controls: &[Control],
    fields: Vec<(String, Vec<String>)>,
    evidence: Vec<(String, String)>,
    press: Option<String>,
) -> Suggestion {
    let mut frames: Vec<String> = Vec::new();
    for (_, refs) in &fields {
        for reference in refs {
            if let Some(control) = controls.iter().find(|c| &c.reference == reference)
                && !frames.contains(&control.origin)
            {
                frames.push(control.origin.clone());
            }
        }
    }
    let id = suggestion_id(
        &item.item,
        item.revision,
        snapshot,
        &fields,
        press.as_deref(),
    );
    Suggestion {
        id,
        item: item.item.clone(),
        revision: item.revision,
        snapshot: snapshot.to_string(),
        fields,
        press,
        evidence,
        frames,
    }
}

/// A suggestion's id: the same mapping on the same snapshot and item
/// revision always gets the same one, so a fill can recompute it.
fn suggestion_id(
    item: &str,
    revision: u64,
    snapshot: &str,
    fields: &[(String, Vec<String>)],
    press: Option<&str>,
) -> String {
    let made = json!([item, revision, snapshot, fields, press]).to_string();
    format!("s{}", &to_hex(&Sha256::digest(made.as_bytes()))[..10])
}

/// The page's forms' other buttons and links, unclassified: the ways out
/// of a sign-in the agent may read and click.
pub fn alternatives(controls: &[Control], presses: &[&str]) -> Vec<Value> {
    controls
        .iter()
        .filter(|c| {
            c.clickable
                && c.unusable.is_none()
                && !presses.contains(&c.reference.as_str())
                && c.form.is_some()
        })
        .map(|c| json!({"ref": c.reference, "role": c.role, "name": c.name}))
        .collect()
}

/// The page's fields a value could go into, as refs, for a `needs_fields`.
pub fn candidates(controls: &[Control]) -> Vec<Value> {
    controls
        .iter()
        .filter(|c| c.eligible() || (c.submit && c.unusable.is_none()))
        .map(|c| {
            let mut shown = json!({"ref": c.reference, "role": c.role, "name": c.name});
            if let Some(token) = c.token() {
                shown["autocomplete"] = json!(token);
            }
            shown
        })
        .collect()
}

/// What item field `label` of an item of `kind` is, for the checks.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Password,
    Username,
    Otp,
    /// A card's number or code: `cc-number` or `cc-csc`.
    CardSecret(&'static str),
    /// Anything else, with the tokens that fit it (none: any).
    Other(&'static [&'static str]),
}

fn role(item: &Meta, label: &str, control: &Control) -> Role {
    let named = || {
        item.fields
            .iter()
            .any(|f| f.label == label && f.custom && f.hidden)
    };
    match (item.kind, label) {
        ("login", _) if control.password() && named() => Role::Password,
        ("login", "password") => Role::Password,
        ("login", "username" | "email" | "login" | "user") => Role::Username,
        ("login", "otp") => Role::Otp,
        ("card", "number") => Role::CardSecret("cc-number"),
        ("card", "code" | "cvv" | "security code") => Role::CardSecret("cc-csc"),
        ("card", "expiry") => Role::Other(&["cc-exp"]),
        ("card", "expiry month") => Role::Other(&["cc-exp-month", "cc-exp"]),
        ("card", "expiry year") => Role::Other(&["cc-exp-year", "cc-exp"]),
        ("card", "cardholder name") => Role::Other(&["cc-name"]),
        ("card", "brand") => Role::Other(&["cc-type"]),
        ("identity", "username") => Role::Other(&["username", "email"]),
        ("identity", "first name") => Role::Other(&["given-name"]),
        ("identity", "middle name") => Role::Other(&["additional-name"]),
        ("identity", "last name") => Role::Other(&["family-name"]),
        ("identity", "full name") => Role::Other(&["name"]),
        ("identity", "title") => Role::Other(&["honorific-prefix"]),
        ("identity", "company") => Role::Other(&["organization"]),
        ("identity", "email") => Role::Other(&["email", "username"]),
        ("identity", "phone") => {
            Role::Other(&["tel", "tel-national", "tel-local", "tel-country-code"])
        }
        ("identity", "address1") => Role::Other(&["address-line1", "street-address"]),
        ("identity", "address2") => Role::Other(&["address-line2"]),
        ("identity", "address3") => Role::Other(&["address-line3"]),
        ("identity", "city") => Role::Other(&["address-level2"]),
        ("identity", "state") => Role::Other(&["address-level1"]),
        ("identity", "postal code") => Role::Other(&["postal-code"]),
        ("identity", "country") => Role::Other(&["country", "country-name"]),
        ("identity", "date of birth") => Role::Other(&["bday"]),
        _ => Role::Other(&[]),
    }
}

/// Whether item field `label` of an item of `kind` may go into `control`:
/// `Err` with the reason when the page's own markup contradicts it, else
/// the token it carries when that is a weak mismatch (`hint_mismatch`).
pub fn check(item: &Meta, label: &str, control: &Control) -> Result<Option<String>, String> {
    if !control.takes_value() {
        return Err(format!(
            "{} is not a field a value goes into",
            control.reference
        ));
    }
    if let Some(why) = &control.unusable {
        return Err(format!("{}: {why}", control.reference));
    }
    if control.tag == "select" && item.kind == "login" && secret_field(item, label) {
        return Err(format!("{} is a dropdown", control.reference));
    }
    let token = control.token();
    let marked = |t: &str| format!("{} is marked autocomplete={t}", control.reference);
    let card_token = token.is_some_and(|t| t.starts_with("cc-"));
    let search = control.kind == "search";
    match role(item, label, control) {
        Role::Password | Role::Otp if control.masked_card_secret().is_some() => {
            Err(format!("{} is a masked card field", control.reference))
        }
        Role::Password => {
            if let Some(t) = token.filter(|t| *t == "one-time-code" || t.starts_with("cc-")) {
                return Err(marked(t));
            }
            if search {
                return Err(format!("{} is a search field", control.reference));
            }
            if !control.password() && !(control.tag == "input" && token == Some("current-password"))
            {
                return Err(format!(
                    "{} is not a password field (neither type=password nor autocomplete=current-password)",
                    control.reference
                ));
            }
            Ok(None)
        }
        Role::Username => {
            if control.password() {
                return Err(format!("{} is a password field", control.reference));
            }
            if let Some(t) = token.filter(|t| {
                matches!(*t, "one-time-code" | "new-password" | "current-password")
                    || t.starts_with("cc-")
            }) {
                return Err(marked(t));
            }
            if search {
                return Err(format!("{} is a search field", control.reference));
            }
            Ok(token
                .filter(|t| !matches!(*t, "username" | "email"))
                .map(str::to_string))
        }
        Role::Otp => {
            if control.password() && token == Some("current-password") {
                return Err(format!(
                    "{} is the sign-in's password field",
                    control.reference
                ));
            }
            if let Some(t) =
                token.filter(|t| matches!(*t, "username" | "email") || t.starts_with("cc-"))
            {
                return Err(marked(t));
            }
            Ok(token.filter(|t| *t != "one-time-code").map(str::to_string))
        }
        Role::CardSecret(wanted) => {
            let standard = control.tag == "input" && card_input(&control.kind);
            if !(standard || control.masked_card_secret() == Some(wanted)) {
                let kind = match control.tag.as_str() {
                    "input" => &control.kind,
                    _ => &control.tag,
                };
                let target = &control.reference;
                return Err(format!("{target} has an unsupported input type ({kind})"));
            }
            if let Some(t) = token.filter(|t| *t != wanted) {
                return Err(marked(t));
            }
            Ok(None)
        }
        Role::Other(fits) => {
            if control.password() {
                return Err(format!("{} is a password field", control.reference));
            }
            if card_token && item.kind != "card" {
                return Err(marked(token.unwrap_or_default()));
            }
            Ok(token
                .filter(|t| !fits.is_empty() && !fits.contains(t))
                .map(str::to_string))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::classify::Field;

    fn field(label: &str, hidden: bool) -> Field {
        Field {
            label: label.into(),
            hidden,
            custom: false,
            alias: false,
        }
    }

    fn meta(kind: &'static str, fields: &[(&str, bool)], totp: bool) -> Meta {
        Meta {
            item: "v1".into(),
            revision: 3,
            kind,
            title: "Shop".into(),
            username: None,
            sites: vec!["shop.example".into()],
            other_top_sites: vec![],
            fields: fields.iter().map(|(l, h)| field(l, *h)).collect(),
            totp,
        }
    }

    fn check(kind: &'static str, label: &str, control: &Control) -> Result<Option<String>, String> {
        super::check(&meta(kind, &[], false), label, control)
    }

    fn login() -> Meta {
        meta("login", &[("username", false), ("password", true)], true)
    }

    /// An input in form 0 of frame f0.
    fn input(reference: &str, kind: &str, autocomplete: &str) -> Control {
        Control {
            reference: reference.into(),
            frame: "f0".into(),
            origin: "https://shop.example".into(),
            tag: "input".into(),
            kind: kind.into(),
            hint: hint(autocomplete),
            form: Some("f0#0".into()),
            role: "textbox".into(),
            name: reference.into(),
            ..Control::default()
        }
    }

    fn submit(reference: &str) -> Control {
        Control {
            reference: reference.into(),
            frame: "f0".into(),
            tag: "button".into(),
            form: Some("f0#0".into()),
            submit: true,
            clickable: true,
            role: "button".into(),
            ..Control::default()
        }
    }

    #[test]
    fn formless_login_requires_one_exact_submit_name() {
        let mut controls = [input("e1", "password", ""), submit("e2"), submit("e3")];
        for c in &mut controls {
            c.form = None;
        }
        for name in ["Continue", "Next"] {
            controls[1].name = name.into();
            assert_eq!(suggest(&login(), "o1", &controls[..2])[0].press, None);
        }
        controls[1].name = "Log in with verification code".into();
        for name in [" Log In ", "LOGIN", "Sign in"] {
            controls[2].name = name.into();
            assert_eq!(
                suggest(&login(), "o1", &controls)[0].press.as_deref(),
                Some("e3")
            );
        }
        controls[1].name = "Sign in".into();
        assert_eq!(suggest(&login(), "o1", &controls)[0].press, None);
    }

    fn in_form(mut control: Control, form: &str) -> Control {
        control.form = Some(form.into());
        control
    }

    #[test]
    fn autocomplete_tokens_parse_with_their_qualifiers() {
        assert_eq!(hint("username").field.as_deref(), Some("username"));
        assert_eq!(
            hint("section-a shipping address-line1").field.as_deref(),
            Some("address-line1")
        );
        assert_eq!(hint("billing work email").field.as_deref(), Some("email"));
        let both = hint("username webauthn");
        assert_eq!(
            (both.field.as_deref(), both.webauthn),
            (Some("username"), true)
        );
        for ignored in ["on", "off", "password", "", "username email"] {
            assert_eq!(hint(ignored).field, None, "{ignored:?}");
        }
    }

    #[test]
    fn a_login_is_suggested_from_tokens_and_from_the_field_before_the_password() {
        let tokened = [
            input("e1", "email", "username"),
            input("e2", "password", "current-password"),
            submit("e3"),
        ];
        let [made] = suggest(&login(), "o1", &tokened).try_into().unwrap();
        assert_eq!(
            made.fields,
            [
                ("username".into(), vec!["e1".into()]),
                ("password".into(), vec!["e2".into()])
            ]
        );
        assert_eq!(made.press.as_deref(), Some("e3"));
        assert_eq!(made.evidence[1].1, "autocomplete=current-password");
        // The same mapping again gets the same id; another snapshot does not.
        assert_eq!(suggest(&login(), "o1", &tokened)[0].id, made.id);
        assert_ne!(suggest(&login(), "o2", &tokened)[0].id, made.id);

        let bare = [
            input("e1", "text", ""),
            input("e2", "password", "off"),
            submit("e3"),
        ];
        let [made] = suggest(&login(), "o1", &bare).try_into().unwrap();
        assert_eq!(made.evidence[0].1, "the text field before the password");
        assert_eq!(made.evidence[1].1, "type=password");
    }

    #[test]
    fn an_identifier_stage_needs_a_username_token() {
        let lone = [input("e1", "email", "username webauthn"), submit("e2")];
        let [made] = suggest(&login(), "o1", &lone).try_into().unwrap();
        assert_eq!(made.fields, [("username".into(), vec!["e1".into()])]);
        assert_eq!(offers(&lone), ["username_only", "passkey"]);
        assert!(!passkey_stage(&offers(&lone)));
        // A newsletter box: an email token alone is no sign-in.
        let newsletter = [input("e1", "email", "email"), submit("e2")];
        assert!(suggest(&login(), "o1", &newsletter).is_empty());
        assert!(!sign_in(&offers(&newsletter)));
    }

    #[test]
    fn no_suggestion_on_registration_codes_or_ambiguity() {
        let signup = [
            input("e1", "email", "username"),
            input("e2", "password", "new-password"),
            submit("e3"),
        ];
        assert!(suggest(&login(), "o1", &signup).is_empty());
        let twice = [
            input("e1", "email", ""),
            input("e2", "password", ""),
            input("e3", "password", ""),
            submit("e4"),
        ];
        assert!(suggest(&login(), "o1", &twice).is_empty());
        let code = [input("e1", "text", "one-time-code"), submit("e2")];
        assert!(suggest(&login(), "o1", &code).is_empty());
        assert!(code_stage(&offers(&code)));
        let two_before = [
            input("e1", "text", ""),
            input("e2", "text", ""),
            input("e3", "password", ""),
        ];
        assert!(suggest(&login(), "o1", &two_before).is_empty());
        // Two submit buttons: the mapping, with no press.
        let two_buttons = [
            input("e1", "email", "username"),
            input("e2", "password", ""),
            submit("e3"),
            submit("e4"),
        ];
        assert_eq!(suggest(&login(), "o1", &two_buttons)[0].press, None);
    }

    #[test]
    fn hidden_duplicates_are_never_suggested_and_two_forms_get_one_each() {
        let card = meta(
            "card",
            &[
                ("number", true),
                ("code", true),
                ("expiry", false),
                ("cardholder name", false),
            ],
            false,
        );
        let mut hidden = input("e9", "text", "cc-number");
        hidden.unusable = Some("hidden".into());
        let page = [
            hidden,
            input("e1", "text", "cc-number"),
            input("e2", "text", "cc-exp"),
            input("e3", "text", "cc-csc"),
            submit("e4"),
        ];
        let [made] = suggest(&card, "o1", &page).try_into().unwrap();
        assert_eq!(made.fields[0], ("number".into(), vec!["e1".into()]));
        assert_eq!(made.press, None);
        assert!(
            made.fields
                .iter()
                .any(|(label, _)| secret_field(&card, label))
        );
        // Nor does an identity's, its form's submit button notwithstanding.
        let identity = meta("identity", &[("first name", false)], false);
        let form = [input("e1", "text", "given-name"), submit("e2")];
        let [made] = suggest(&identity, "o1", &form).try_into().unwrap();
        assert_eq!(made.press, None);

        let two = [
            input("e1", "email", "username"),
            input("e2", "password", "current-password"),
            submit("e3"),
            in_form(input("e4", "email", "username"), "f0#1"),
            in_form(input("e5", "password", "current-password"), "f0#1"),
            in_form(submit("e6"), "f0#1"),
        ];
        let made = suggest(&login(), "o1", &two);
        assert_eq!(made.len(), 2);
        assert_eq!(made[1].press.as_deref(), Some("e6"));
    }

    #[test]
    fn a_card_without_the_field_the_page_asks_for_gets_no_suggestion() {
        let card = meta("card", &[("number", true), ("expiry", false)], false);
        let mut masked = input("e2", "password", "");
        masked.beside_number = true;
        for code in [masked, input("e2", "text", "cc-csc")] {
            let page = [input("e1", "text", "cc-number"), code];
            assert!(suggest(&card, "o1", &page).is_empty());
        }
    }

    #[test]
    fn masked_card_fields_take_only_the_matching_secret() {
        for (token, accepted, rejected) in [
            ("billing cc-number", "number", "code"),
            ("billing cc-csc", "code", "number"),
        ] {
            let masked = input("e1", "password", token);
            assert_eq!(check("card", accepted, &masked), Ok(None));
            assert!(check("card", rejected, &masked).is_err());
            assert!(check("login", "password", &masked).is_err());
            assert!(!offers(&[masked]).contains(&"password"));
            for other in ["", "current-password", "new-password", "one-time-code"] {
                assert!(check("card", accepted, &input("e1", "password", other)).is_err());
            }
        }
    }

    #[test]
    fn a_masked_number_needs_an_explicit_hint_to_identify_the_code_after_it() {
        for (hint, allowed) in [
            ("cc-number", true),
            ("off", false),
            ("current-password", false),
        ] {
            let code = Control::of(&json!({
                "tag": "input", "type": "password",
                "before_code": [
                    {"type": "password", "named": "cc-exp"},
                    {"type": "password", "autocomplete": hint, "named": "cc-number"}
                ]
            }));
            assert_eq!(check("card", "code", &code).is_ok(), allowed);
            if allowed {
                assert!(check("login", "password", &code).is_err());
            }
        }
    }

    #[test]
    fn only_the_card_code_can_go_into_a_masked_csc() {
        let masked = input("e1", "password", "billing cc-csc");
        let user = input("e2", "text", "username");
        let mut checkout = [user, masked.clone(), submit("pay")];
        for reason in [None, Some("read-only".into())] {
            checkout[1].unusable = reason;
            assert!(suggest(&login(), "o1", &checkout).is_empty());
            assert!(!offers(&checkout).contains(&"username_only"));
        }
        checkout[0].missing_password = true;
        assert!(suggest(&login(), "o1", &checkout[..1]).is_empty());
        for label in ["code", "cvv", "security code"] {
            assert_eq!(check("card", label, &masked), Ok(None));
        }
    }

    #[test]
    fn the_checks_refuse_what_the_markup_contradicts() {
        let mut item = meta("login", &[("PIN", true), ("username", false)], true);
        item.fields[0].custom = true;
        let mut list = input("e1", "select-one", "");
        list.tag = "select".into();
        for label in ["PIN", "password", "otp"] {
            assert!(super::check(&item, label, &list).is_err(), "{label}");
        }
        assert!(super::check(&item, "username", &list).is_ok());
        let refused = |kind: &'static str, label: &str, control: Control| {
            check(kind, label, &control).unwrap_err()
        };
        refused("login", "password", input("e1", "text", ""));
        // A sign-up's password box takes the login's password.
        assert!(
            check(
                "login",
                "password",
                &input("e1", "password", "new-password")
            )
            .is_ok()
        );
        refused("login", "password", input("e1", "text", "new-password"));
        refused("login", "username", input("e1", "password", ""));
        refused("login", "otp", input("e1", "password", "current-password"));
        let mut area = input("e1", "", "");
        area.tag = "textarea".into();
        assert!(refused("card", "number", area).contains("textarea"));
        refused("card", "number", input("e1", "search", ""));
        refused("card", "number", input("e1", "text", "email"));
        refused("identity", "first name", input("e1", "text", "cc-number"));
        let mut covered = input("e1", "text", "");
        covered.unusable = Some("something covers it".into());
        refused("identity", "city", covered);

        // Allowed: a revealed password, an unhinted card field, and a weak
        // mismatch, flagged.
        assert_eq!(
            check(
                "login",
                "password",
                &input("e1", "text", "current-password")
            ),
            Ok(None)
        );
        assert_eq!(check("card", "number", &input("e1", "text", "")), Ok(None));
        assert_eq!(
            check("identity", "email", &input("e1", "tel", "tel-national")),
            Ok(Some("tel-national".into()))
        );
        assert_eq!(
            check("login", "username", &input("e1", "tel", "tel-national")),
            Ok(Some("tel-national".into()))
        );
    }
}
