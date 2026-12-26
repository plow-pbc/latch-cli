//! The host's half of `fill`, for every vault kind: what a fill may use on
//! a page (`offered`, for `observe` and plans), a suggestion taken by its
//! id (`resolve`), and the fill itself, run in the worker's steps
//! (`core/fill.rs`):
//!
//! 1. **Gate.** Any session may use any item; where it may go is the
//!    site rule's question (step 4). A mapping that includes a login's
//!    secret (a password, a code) needs a press button: the secret leaves
//!    the page before the agent is back. A card or an identity is filled
//!    like any other field, judged as any fill is, and presses nothing:
//!    the agent presses the page's button (Pay, Submit) itself, and until the page takes the
//!    values, latch keeps them out of what the agent can read (below).
//! 2. **Pause and prepare.** The browser is held: every other call in the
//!    session gets `session_paused`. The worker
//!    reports what the page's markup says of each mapped element.
//! 3. **Check.** Each element must take its item field (`suggest::check`):
//!    what the markup contradicts is refused `bad_target`, before any value
//!    leaves the vault.
//! 4. **Match.** Each field frame's origin and the top-level origin must
//!    pass the item kind's site rule (`vault::sites`). Only then is a value
//!    released, one at a time, into the worker's private pipe.
//! 5. **Submit, clean up, resume.** latch presses the mapping's button,
//!    waits for the values to leave the page, and lets the agent back in.
//!    Cleanup it cannot confirm leaves the session paused.
//!
//! A login whose mapping has no password (an identifier stage) goes on
//! within the same pause: after its button, latch reads the next stage
//! itself, and fills the password there only when exactly one field takes
//! it, its form is no registration and has a single submit button, and
//! the origins pass again. Anything else ends the fill after cleanup with
//! `needs_fields`, the new stage's fields shown.
//!
//! The result says `submitted`, never "logged in" or "paid", with each
//! field's outcome. The audit records the item, its revision, the mapping
//! by ref, where it came from (a suggestion's id, or the agent), the
//! stages, the origins, any `hint_mismatch`, and the outcome: never a
//! value.
//!
//! A fill with no press leaves its values on the page for the agent to
//! submit. While they are there, `eval` is refused, screenshots show the
//! filled fields blank, and a GET request carrying a secret is stopped;
//! the values go with the page.

use std::sync::atomic::Ordering;

use serde_json::{Map, Value, json};

use super::OWN_SAFARI;
use super::host::{Browsers, Entry, paused, take_audit};
use super::judged::Checking;
use super::plan::Op;
use super::session::Session;
use super::shown::Filled;
use super::suggest::{self, Control};
use crate::failure::{Failure, code};
use crate::vault::item::{Item, Meta};
use crate::vault::store::Backend;
use crate::vault::{classify, dates, sites, totp};

fn item_of(browsers: &Browsers, args: &Value) -> Result<Item, Failure> {
    let id = args["item"].as_str().ok_or_else(|| {
        Failure::new(
            code::bad_arguments,
            "name the vault item with --item".into(),
        )
    })?;
    browsers.vault.with(|store| {
        store
            .item(id)
            .ok_or_else(|| Failure::new(code::no_such_item, format!("there is no vault item {id}")))
    })
}

/// `args` with its `--item` as the item's id: an item's id, checked; with
/// no `--item`, the one login saved for the site of the session's page.
/// Anything else is refused before the fill is judged, so the judge is
/// shown the item as the vault holds it.
pub async fn named(browsers: &Browsers, entry: &Entry, args: &Value) -> Result<Value, Failure> {
    let id = match args["item"].as_str() {
        Some(given) => known(browsers, given)?,
        None => saved_here(browsers, entry).await?,
    };
    let mut named = args.clone();
    named["item"] = json!(id);
    Ok(named)
}

/// A `do`'s `args` with its plan's items checked as `named` checks a
/// fill's, before any of the plan is judged: the items it may fill from,
/// and each fill step's, a step naming none taking the login saved for the
/// page's site, the page its refs are on.
pub async fn named_in_plan(
    browsers: &Browsers,
    entry: &Entry,
    args: &Value,
) -> Result<Value, Failure> {
    let mut plan: super::plan::Plan =
        serde_json::from_value(args["plan"].clone()).map_err(|err| {
            Failure::new(code::bad_arguments, format!("the plan is malformed: {err}"))
        })?;
    for item in &plan.items {
        known(browsers, item)?;
    }
    let mut here: Option<String> = None;
    let fills = plan
        .steps
        .iter_mut()
        .filter_map(|step| step.literal.as_mut())
        .filter(|literal| literal.op == Op::Fill);
    for literal in fills {
        if let Some(given) = &literal.item {
            known(browsers, given)?;
            continue;
        }
        literal.item = Some(match &here {
            Some(id) => id.clone(),
            None => here.insert(saved_here(browsers, entry).await?).clone(),
        });
    }
    let mut named = args.clone();
    named["plan"] = serde_json::to_value(&plan).expect("a plan serializes");
    Ok(named)
}

/// Where a caller finds an item's id.
const LISTED: &str =
    "`latch vault list --site SITE` shows the items saved for a site, each id, title and sites";

/// `given`, if it is an item's id.
fn known(browsers: &Browsers, given: &str) -> Result<String, Failure> {
    browsers.vault.with(|store| {
        store.item(given).map(|_| given.to_string()).ok_or_else(|| {
            Failure::new(
                code::no_such_item,
                format!(
                    "there is no vault item {given}: name an item by its id (vN); {LISTED}. Or leave out --item on a site's sign-in page to use the login saved for that site"
                ),
            )
        })
    })
}

/// The one login saved for the site of the session's page, by the login
/// site rule. With several, the refusal lists them, id and title, for the
/// agent to name one; no other item is named.
async fn saved_here(browsers: &Browsers, entry: &Entry) -> Result<String, Failure> {
    let page = super::judged::page(browsers, entry).await?;
    let origin = url::Url::parse(&page.url)
        .ok()
        .map(|url| url.origin().ascii_serialization());
    let saved: Vec<Meta> = browsers
        .vault
        .list_if_present()
        .into_iter()
        .filter(|meta| {
            meta.kind == "login"
                && origin
                    .as_deref()
                    .is_some_and(|origin| sites::allows(meta, origin, origin).is_ok())
        })
        .collect();
    let site = sites::site_of(&page.url).unwrap_or(page.url);
    match saved.as_slice() {
        [meta] => Ok(meta.item.clone()),
        [] => Err(Failure::new(
            code::no_such_item,
            format!(
                "no login in the vault is saved for {site}: {LISTED}; open the sign-in page of a site one is saved for, or name the item with --item and its id. {OWN_SAFARI}. A card is never picked for you: at a checkout, `observe` lists the cards under `fill.items`; fill one with --item"
            ),
        )),
        several => {
            let listed: Vec<Value> = several
                .iter()
                .map(|meta| json!({"item": meta.item, "title": meta.title}))
                .collect();
            let names: Vec<String> = several
                .iter()
                .map(|meta| format!("{} ({})", meta.item, meta.title))
                .collect();
            let mut failure = Failure::new(
                code::which_item,
                format!(
                    "{} logins are saved for {site}: name one with --item: {}",
                    several.len(),
                    names.join(", ")
                ),
            );
            failure.details = json!({"items": listed});
            Err(failure)
        }
    }
}

/// What a fill could use on a page, for `observe`, a `needs_fields` and a
/// plan's pass: the vault items that fit it (by their kind's site rule for
/// a frame holding a field, under the top-level page), each with the fields
/// it holds and never a value; what the page asks for; latch's suggestions
/// for those items; and the page's other buttons and links in its forms.
pub fn offered(browsers: &Browsers, inventory: &Value) -> Value {
    let controls = controls_of(inventory);
    let snapshot = inventory["snapshot"].as_str().unwrap_or_default();
    let top = browsers.origin_as(inventory["top_origin"].as_str().unwrap_or("opaque"));
    let mut frames: Vec<String> = Vec::new();
    for control in controls.iter().filter(|c| c.takes_value()) {
        let origin = browsers.origin_as(&control.origin);
        if !frames.contains(&origin) {
            frames.push(origin);
        }
    }
    let mut items = Vec::new();
    let mut suggestions = Vec::new();
    for meta in browsers.vault.list_if_present() {
        if !frames
            .iter()
            .any(|frame| sites::allows(&meta, frame, &top).is_ok())
        {
            continue;
        }
        for made in suggest::suggest(&meta, snapshot, &controls) {
            let allowed = made
                .frames
                .iter()
                .all(|frame| sites::allows(&meta, &browsers.origin_as(frame), &top).is_ok());
            if allowed {
                let mut shown = made.to_json();
                shown["frames"] = json!(
                    made.frames
                        .iter()
                        .map(|f| browsers.origin_as(f))
                        .collect::<Vec<_>>()
                );
                suggestions.push(shown);
            }
        }
        items.push(holding(&meta));
    }
    let presses: Vec<&str> = suggestions
        .iter()
        .filter_map(|s| s["press"].as_str())
        .collect();
    let alternatives = suggest::alternatives(&controls, &presses);
    json!({
        "snapshot": snapshot,
        "items": items,
        "page_offers": suggest::offers(&controls),
        "suggestions": suggestions,
        "alternatives": alternatives,
    })
}

/// An item as a fill may use it: its fields, each present, and secret or
/// derived where so. Never a value, and no username.
pub fn holding(meta: &Meta) -> Value {
    let mut fields = Vec::new();
    for field in meta.fields.iter().filter(|f| !f.alias) {
        if field.label == classify::TOTP {
            continue;
        }
        let mut shown = json!({"id": field.label, "present": true});
        if suggest::secret_field(meta, &field.label) {
            shown["secret"] = json!(true);
        }
        fields.push(shown);
    }
    if meta.kind == "login" && meta.totp {
        fields.push(json!({"id": "otp", "present": true, "secret": true, "derived": "totp"}));
    }
    json!({"item": meta.item, "title": meta.title, "kind": meta.kind,
           "revision": meta.revision, "fields": fields})
}

/// The elements of a worker's inventory, as a fill sees them.
pub fn controls_of(inventory: &Value) -> Vec<Control> {
    inventory["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Control::of)
        .collect()
}

/// A fill's mapping as it is carried out: a suggestion's, and a code's
/// boxes (`code_boxes`).
pub async fn resolve(browsers: &Browsers, entry: &Entry, args: &Value) -> Result<Value, Failure> {
    let resolved = suggested(browsers, entry, args).await?;
    code_boxes(browsers, entry, resolved).await
}

/// A login's code mapped to its first box alone, where the page asks for it
/// a character a box: the one-character boxes right after it, in its frame
/// and form, take the rest, each judged, set and confirmed as if named.
async fn code_boxes(browsers: &Browsers, entry: &Entry, mut args: Value) -> Result<Value, Failure> {
    let Some(at) = args["fields"].as_array().and_then(|fields| {
        fields.iter().position(|pair| {
            pair[0] == "otp" && pair[1].as_array().is_some_and(|refs| refs.len() == 1)
        })
    }) else {
        return Ok(args);
    };
    if item_of(browsers, &args)?.meta().kind != "login" {
        return Ok(args);
    }
    let inventory = worker(
        entry,
        json!({"op": "fill_inventory", "snapshot": args["snapshot"]}),
    )
    .await?;
    let controls = controls_of(&inventory);
    let one = |c: &Control| c.tag == "input" && c.takes_value() && c.max_length == Some(1);
    let first = &args["fields"][at][1][0];
    let Some(start) = controls
        .iter()
        .position(|c| *first == c.reference.as_str() && one(c))
    else {
        return Ok(args);
    };
    let head = &controls[start];
    let boxes: Vec<&str> = controls[start..]
        .iter()
        .take_while(|c| one(c) && c.frame == head.frame && c.form == head.form)
        .map(|c| c.reference.as_str())
        .collect();
    args["fields"][at][1] = json!(boxes);
    args["snapshot"] = inventory["snapshot"].clone();
    Ok(args)
}

/// A fill that takes suggestion `suggested`, as the explicit mapping it
/// stands for: recomputed on its snapshot now, for the item as it is. A
/// suggestion that no longer comes out the same is refused `stale_snapshot`,
/// with the page as it is now and its suggestions; latch never maps anew
/// on its own. Arguments with no suggestion come back as they are.
async fn suggested(browsers: &Browsers, entry: &Entry, args: &Value) -> Result<Value, Failure> {
    let Some(id) = args["suggested"].as_str() else {
        return Ok(args.clone());
    };
    let item = item_of(browsers, args)?;
    let meta = item.meta();
    let inventory = worker(
        entry,
        json!({"op": "fill_inventory", "snapshot": args["snapshot"]}),
    )
    .await;
    let found = inventory.as_ref().ok().and_then(|inventory| {
        let snapshot = inventory["snapshot"].as_str().unwrap_or_default();
        suggest::suggest(&meta, snapshot, &controls_of(inventory))
            .into_iter()
            .find(|s| s.id == id)
    });
    let Some(found) = found else {
        let mut failure = Failure::new(
            code::stale_snapshot,
            format!(
                "suggestion {id} no longer fits the page or item {} as they are now; nothing was released. Use one of the fresh suggestions, or map the fields yourself",
                meta.item
            ),
        );
        if let Ok((page, _)) = worker_with(entry, json!({"op": "observe"})).await {
            let fresh = worker(
                entry,
                json!({"op": "fill_inventory", "snapshot": page["snapshot"]}),
            )
            .await
            .map(|inventory| offered(browsers, &inventory))
            .unwrap_or(Value::Null);
            failure.details = json!({"page": page, "fill": fresh});
        }
        return Err(failure);
    };
    let mut resolved = args.clone();
    if let Some(object) = resolved.as_object_mut() {
        object.remove("suggested");
        object.insert(
            "fields".into(),
            json!(
                found
                    .fields
                    .iter()
                    .map(|(label, refs)| json!([label, refs]))
                    .collect::<Vec<_>>()
            ),
        );
        object.insert("snapshot".into(), json!(found.snapshot));
        object.insert("suggestion".into(), json!(found.id));
        if object.get("press").is_none_or(Value::is_null) {
            object.insert("press".into(), json!(found.press));
        }
    }
    Ok(resolved)
}

/// One worker call outside a fill's pause: refused while another fill
/// holds the browser.
async fn worker(entry: &Entry, call: Value) -> Result<Value, Failure> {
    worker_with(entry, call).await.map(|(result, _)| result)
}

async fn worker_with(entry: &Entry, call: Value) -> Result<(Value, Value), Failure> {
    if entry.runtime.filling.load(Ordering::SeqCst) {
        return Err(paused());
    }
    let mut session = entry.agent_session().await?;
    let reply = session.call(call).await?;
    Ok((reply.result, reply.audit))
}

fn bad_target(label: &str, why: &str) -> Failure {
    let mut failure = Failure::new(
        code::bad_target,
        format!("nothing was released: {label} can't go there: {why}"),
    );
    failure.details = json!({"field": label, "reason": why});
    failure
}

/// Refuses a card that `lacks` something the page `asked` for.
fn incomplete(meta: &Meta, lacks: &[&str], asked: &[&str]) -> Result<(), Failure> {
    let missing: Vec<&str> = lacks
        .iter()
        .copied()
        .filter(|label| asked.contains(label))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut failure = Failure::new(
        code::card_incomplete,
        format!(
            "nothing was filled: this page asks for the {}, and the card {:?} has none. Ask the owner to add what's missing with `latch vault edit {}`",
            missing.join(", "),
            meta.title,
            meta.item,
        ),
    );
    failure.details = json!({"missing": missing});
    Err(failure)
}

/// `checking` binds the release to the judged site or checkout frames.
pub async fn run(
    browsers: &Browsers,
    entry: &Entry,
    args: &Value,
    checking: Option<&Checking>,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    let args = &resolve(browsers, entry, args).await?;
    let item = item_of(browsers, args)?;
    audit.insert("item".into(), json!(item.id));
    let meta = item.meta();
    audit.insert("kind".into(), json!(meta.kind));
    audit.insert("revision".into(), json!(meta.revision));
    audit.insert(
        "source".into(),
        args.get("suggestion")
            .cloned()
            .unwrap_or_else(|| json!("agent")),
    );
    let plan = Plan::of(&item, args)?;
    audit.insert("mapping".into(), plan.mapping());
    let lacks = item.card_missing();
    if !lacks.is_empty() {
        let inventory = worker(
            entry,
            json!({"op": "fill_inventory", "snapshot": args["snapshot"]}),
        )
        .await?;
        let asked = suggest::card_asks(&controls_of(&inventory));
        incomplete(&meta, &lacks, &asked)?;
    }
    if entry.runtime.filling.swap(true, Ordering::SeqCst) {
        return Err(paused());
    }
    entry.runtime.pauses.fetch_add(1, Ordering::SeqCst);
    let mut session = match entry.agent_session().await {
        Ok(session) => session,
        Err(failure) => {
            entry.runtime.filling.store(false, Ordering::SeqCst);
            return Err(failure);
        }
    };
    let result = fill(browsers, &mut session, &item, &plan, args, checking, audit).await;
    // A card or an identity secret whose values went toward the page: the
    // gatekeeper is shown the card's number by its last four digits from
    // now on, and the secret not at all.
    if audit.get("released") == Some(&json!(true)) {
        let mut filled = Vec::new();
        if meta.kind == "card"
            && let Ok(number) = release(&item, "number")
        {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                filled.push(Filled::Card(digits));
            }
        }
        if meta.kind == "identity" {
            for (label, _) in &plan.fields {
                if suggest::secret_field(&meta, label)
                    && let Ok(value) = release(&item, label)
                    && !value.is_empty()
                {
                    filled.push(Filled::Secret(value));
                }
            }
        }
        let mut masks = entry.masks.lock().expect("masks lock");
        for value in filled {
            if !masks.contains(&value) {
                masks.push(value);
            }
        }
    }
    entry.runtime.filling.store(false, Ordering::SeqCst);
    result
}

/// What the agent asked to fill, checked against the item.
struct Plan {
    /// Item field, and the refs it goes into: split across them, but a
    /// login's password whole into each (a sign-up's confirm box).
    fields: Vec<(String, Vec<String>)>,
    press: Option<String>,
}

impl Plan {
    fn mapping(&self) -> Value {
        Value::Object(
            self.fields
                .iter()
                .map(|(label, refs)| (label.clone(), json!(refs)))
                .collect(),
        )
    }

    fn of(item: &Item, args: &Value) -> Result<Plan, Failure> {
        let meta = item.meta();
        let usage = |message: &str| Failure::new(code::bad_arguments, message.to_string());
        let mut fields: Vec<(String, Vec<String>)> = Vec::new();
        for pair in args["fields"].as_array().into_iter().flatten() {
            let label = pair[0].as_str().unwrap_or_default().to_string();
            let refs: Vec<String> = pair[1]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str().map(str::to_string))
                .collect();
            let known = match meta.kind {
                "login" if label == classify::TOTP => {
                    return Err(usage(
                        "a login's authenticator key never leaves the vault: map `otp`, the code computed from it",
                    ));
                }
                "login" if label == "otp" => meta.totp,
                _ => classify::read(&item.raw, &label).is_some(),
            };
            if !known {
                return Err(no_such_field(item, &label));
            }
            if meta.kind == "note"
                && label != "notes"
                && !item
                    .raw
                    .fields
                    .iter()
                    .any(|f| f.name.as_deref() == Some(label.as_str()))
            {
                return Err(usage("a note fills its notes or its own custom fields"));
            }
            if refs.is_empty() {
                return Err(usage("each --field names its refs: FIELD=eN[,eN…]"));
            }
            if fields.iter().any(|(other, _)| *other == label) {
                return Err(usage(&format!(
                    "{label} is mapped twice: name all its boxes in one --field, {label}=eN,eN"
                )));
            }
            for reference in &refs {
                let taken = fields.iter().any(|(_, others)| others.contains(reference))
                    || refs.iter().filter(|r| *r == reference).count() > 1;
                if taken {
                    return Err(bad_target(
                        &label,
                        &format!("{reference} already takes another field"),
                    ));
                }
            }
            fields.push((label, refs));
        }
        if fields.is_empty() {
            return Err(usage(
                "fill needs --field FIELD=eN for each field, or --suggested S",
            ));
        }
        let press = args["press"].as_str().map(str::to_string);
        if matches!(meta.kind, "card" | "identity") && press.is_some() {
            let fill = if meta.kind == "card" {
                "a card fill"
            } else {
                "an identity fill"
            };
            return Err(usage(&format!(
                "{fill} presses nothing: fill it without --press, check the page, then press its button (Pay, Submit) yourself with `do 'click eN'`"
            )));
        }
        // A card's or an identity's values stay on the page for the
        // agent's own press of the page's button; a login's go with its.
        let secret = meta.kind == "login"
            && fields
                .iter()
                .any(|(label, _)| suggest::secret_field(&meta, label));
        if secret && press.is_none() {
            return Err(Failure::new(
                code::press_required,
                "that fill includes the login's password or code, which must leave the page before you are back: add --press eN, the button that submits it".into(),
            ));
        }
        Ok(Plan { fields, press })
    }

    /// An identifier stage: a login's username (by any of its names) mapped
    /// alone, with its button, for an item that holds a password.
    fn identifier_stage(&self, meta: &Meta) -> bool {
        meta.kind == "login"
            && self.press.is_some()
            && matches!(self.fields.as_slice(),
                        [(label, _)] if matches!(label.as_str(), "username" | "email" | "login" | "user"))
            && meta.fields.iter().any(|f| f.label == "password")
    }
}

/// Sends one fill step to the worker; its audit joins the call's.
async fn step(
    session: &mut Session,
    call: Value,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    match session.call(call).await {
        Ok(reply) => {
            if let Some(worker) = reply.audit.as_object() {
                for (key, value) in worker {
                    audit.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
            Ok(reply.result)
        }
        Err(mut failure) => {
            take_audit(&mut failure, audit);
            Err(failure)
        }
    }
}

async fn fill(
    browsers: &Browsers,
    session: &mut Session,
    item: &Item,
    plan: &Plan,
    args: &Value,
    checking: Option<&Checking>,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    let meta = item.meta();
    let prepare = json!({
        "op": "prepare_fill",
        "snapshot": args["snapshot"],
        "fields": plan.fields,
        "submit": plan.press,
    });
    let prepared = match step(session, prepare, audit).await {
        Ok(prepared) => prepared,
        Err(failure) => return Err(resume_after(session, failure, audit).await),
    };
    let mut outcomes = match checked(&meta, &prepared) {
        Ok(outcomes) => outcomes,
        Err(failure) => return Err(resume_after(session, failure, audit).await),
    };
    if let Err(failure) =
        release_and_set(browsers, session, item, &prepared, checking, None, audit).await
    {
        return Err(stop(session, failure, audit).await);
    }
    let mut stages = 1;
    // What the presses and the waits after them set off, a request the
    // site refused (a 429) among them: the agent hears it with the fill's
    // answer, as `heard` lets it.
    let mut events: Vec<Value> = Vec::new();
    let mut sites = fill_origins(&prepared);
    let mut cleared = false;
    if let Some(press) = &plan.press {
        audit.insert("pressed".into(), json!(press));
        let pressed = json!({"op": "fill_submit", "target": press});
        match step(session, pressed, audit).await {
            Ok(pressed) => events.extend(listed(&pressed["events"])),
            Err(failure) => return Err(stop(session, failure, audit).await),
        }
        if plan.identifier_stage(&meta) {
            let mut second = Map::new();
            let outcome =
                next_stage(browsers, session, item, &sites, &mut events, &mut second).await;
            audit.insert("second_stage".into(), Value::Object(second));
            match outcome {
                Ok(Stage::Filled(more, origins)) => {
                    stages = 2;
                    outcomes.extend(more);
                    sites.extend(origins);
                }
                Ok(Stage::Ended(ended)) => {
                    let failure = stage_ended(browsers, session, ended, audit).await;
                    return Err(failure_events(failure, events, &sites));
                }
                Err(failure) => {
                    let failure = stop(session, failure, audit).await;
                    return Err(failure_events(failure, events, &sites));
                }
            }
        }
        let cleaned = step(session, json!({"op": "fill_cleanup"}), audit).await;
        if let Ok(cleaned) = &cleaned {
            audit.insert(
                "cleared_by_latch".into(),
                cleaned["cleared_by_latch"].clone(),
            );
            events.extend(listed(&cleaned["events"]));
            cleared = cleaned["cleared_by_latch"] == true;
        }
        if !cleaned.as_ref().is_ok_and(|c| c["clean"] == true) {
            // The values may still be on the page: the agent stays out.
            return Err(failure_events(stuck("submitted"), events, &sites));
        }
    }
    audit.insert("stages".into(), json!(stages));
    let mismatches: Vec<&Value> = outcomes
        .iter()
        .filter(|o| o.get("hint_mismatch").is_some())
        .collect();
    if !mismatches.is_empty() {
        audit.insert("hint_mismatch".into(), json!(mismatches));
    }
    // A secret left on the page for the agent's own press goes from it in
    // a while, pressed or not.
    let left = plan.press.is_none()
        && plan
            .fields
            .iter()
            .any(|(label, _)| suggest::secret_field(&meta, label));
    // After a sign-in's submit the answer says what the page shows, for
    // the agent to tell a bounced sign-in from one that moved on.
    let shows = meta.kind == "login" && plan.press.is_some();
    let mut result = step(session, json!({"op": "fill_resume", "shows": shows}), audit).await?;
    if let Some(object) = result.as_object_mut() {
        object.insert("item".into(), json!(item.id));
        object.insert("fields".into(), json!(outcomes));
        object.insert("stages".into(), json!(stages));
        object.insert("submitted".into(), json!(plan.press.is_some()));
        answer_events(object, events, &sites);
        if cleared {
            let engine = session.ready["engine"].as_str().unwrap_or_default();
            object.insert("next".into(), json!(kept(meta.kind, engine)));
        } else if left {
            object.insert("next".into(), json!(LEFT_ON_PAGE));
        }
    }
    Ok(result)
}

/// The way on after a fill that left a secret on the page: the agent looks,
/// then presses the page's own button.
const LEFT_ON_PAGE: &str = "the values are in the page's fields, which you can't read: screenshots show them blank, and `eval` waits until they are gone. Check the page, then press its own button (Pay, Submit) yourself. They go when the page does: leaving it, closing its tab or closing the session";

/// The way on after a submit the page kept: it neither left nor emptied the
/// filled fields, so latch cleared them. That may mean the page refused it,
/// or only that it is still working (a checkout that stays put, a slow
/// payment). A site may drop a sign-in from one engine silently and take it
/// from the other, so a login may be retried once there; anything else may
/// have gone through, and sending it again could repeat an order.
fn kept(kind: &str, engine: &str) -> String {
    if kind != "login" {
        return "the page kept the filled fields after the submit (latch cleared them), which doesn't say whether it went through: don't submit again; check the page, and the site's orders or account, for whether it succeeded, and ask the owner before trying again".into();
    }
    let other = if engine == "camoufox" {
        "chrome"
    } else {
        "camoufox"
    };
    format!(
        "the page kept the filled fields after the submit (latch cleared them), so the sign-in may not have gone through: check the page for an error or a code prompt; with neither and no sign of being signed in, `close` this session and retry once on `open --engine {other}`, then tell the owner which engine worked"
    )
}

/// A fill that stopped, with what it heard (`answer_events`) in its
/// details.
fn failure_events(mut failure: Failure, events: Vec<Value>, sites: &[String]) -> Failure {
    let mut details = failure.details.as_object().cloned().unwrap_or_default();
    answer_events(&mut details, events, sites);
    if !details.is_empty() {
        failure.details = Value::Object(details);
    }
    failure
}

/// A fill's answer's `events`: the resume's own, which the page set off
/// while the values may still have been on it, with all the others, as
/// `heard` lets the agent hear them.
fn answer_events(answer: &mut Map<String, Value>, mut events: Vec<Value>, sites: &[String]) {
    events.extend(listed(&answer.remove("events").unwrap_or_default()));
    let heard = heard(events, sites);
    if !heard.is_empty() {
        answer.insert("events".into(), json!(heard));
    }
}

/// Each prepared element against the item field it takes: the field's
/// outcome (`filled` once set), or `bad_target` for the first that the
/// page's markup contradicts. A login's password in several boxes goes
/// only into password inputs of one form.
fn checked(meta: &Meta, prepared: &Value) -> Result<Vec<Value>, Failure> {
    let mut outcomes = Vec::new();
    for field in prepared["fields"].as_array().into_iter().flatten() {
        let label = field["field"].as_str().unwrap_or_default();
        let boxes: Vec<Control> = field["boxes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(Control::of)
            .collect();
        for control in &boxes {
            if boxes.len() > 1 && whole_in_each(meta, label) {
                if !control.password() {
                    return Err(bad_target(
                        label,
                        &format!(
                            "{} is not a password input, and a password in more than one box goes only into password inputs",
                            control.reference
                        ),
                    ));
                }
                if control.form.is_none() || boxes.iter().any(|c| c.form != control.form) {
                    return Err(bad_target(
                        label,
                        &format!(
                            "{} is not in the same form as the field's other boxes",
                            control.reference
                        ),
                    ));
                }
            }
            let mismatch =
                suggest::check(meta.kind, label, control).map_err(|why| bad_target(label, &why))?;
            let mut outcome =
                json!({"field": label, "ref": control.reference, "outcome": "filled"});
            if let Some(token) = mismatch {
                outcome["hint_mismatch"] = json!(token);
            }
            outcomes.push(outcome);
        }
    }
    Ok(outcomes)
}

/// A login's password goes whole into each of its boxes (a sign-up's
/// confirm box); any other value is split across them.
fn whole_in_each(meta: &Meta, label: &str) -> bool {
    meta.kind == "login" && label == "password"
}

/// How a login's second stage went.
enum Stage {
    /// The password went in and its button was pressed: its outcome, and
    /// the origins the stage's value went to, and its page's.
    Filled(Vec<Value>, Vec<String>),
    /// The stage was no password stage latch fills by itself: why, and the
    /// stage as latch read it.
    Ended(String),
}

/// A login's next stage, after its identifier stage: the password goes in
/// only when exactly one field takes it, on a form that is no registration,
/// with that form's single submit button, and the origins pass again.
async fn next_stage(
    browsers: &Browsers,
    session: &mut Session,
    item: &Item,
    first: &[String],
    events: &mut Vec<Value>,
    audit: &mut Map<String, Value>,
) -> Result<Stage, Failure> {
    let meta = item.meta();
    let stage = step(session, json!({"op": "next_stage"}), audit).await?;
    // What the page did while latch waited for the stage: a refusal of the
    // first stage's submission among it.
    events.extend(listed(&stage["events"]));
    let controls = controls_of(&stage);
    let offers = suggest::offers(&controls);
    audit.insert("page_offers".into(), json!(offers));
    let passwords: Vec<&Control> = controls
        .iter()
        .filter(|c| suggest::check("login", "password", c).is_ok())
        .collect();
    let [password] = passwords.as_slice() else {
        return Ok(Stage::Ended(if passwords.is_empty() {
            format!(
                "the next stage asks for no password ({})",
                described(&offers)
            )
        } else {
            "the next stage has more than one password field".into()
        }));
    };
    let form: Vec<&Control> = controls
        .iter()
        .filter(|c| c.form.is_some() && c.form == password.form)
        .collect();
    if password.form.is_none()
        || !suggest::login_form(&controls, &password.group())
        || form.iter().filter(|c| c.kind == "password").count() > 1
    {
        return Ok(Stage::Ended(
            "the next stage has no complete, unambiguous sign-in form".into(),
        ));
    }
    let submits: Vec<&&Control> = form
        .iter()
        .filter(|c| c.submit && c.unusable.is_none())
        .collect();
    let [submit] = submits.as_slice() else {
        return Ok(Stage::Ended(
            "the next stage's form has no single submit button".into(),
        ));
    };
    let prepare = json!({
        "op": "prepare_fill",
        "snapshot": stage["snapshot"],
        "fields": [["password", [password.reference]]],
        "submit": submit.reference,
    });
    let prepared = step(session, prepare, audit).await?;
    let outcomes = checked(&meta, &prepared)?;
    if let Err(failure) =
        release_and_set(browsers, session, item, &prepared, None, Some(first), audit).await
    {
        return if failure.code == "needs_fields" {
            Ok(Stage::Ended(failure.message))
        } else {
            Err(failure)
        };
    }
    audit.insert("pressed".into(), json!(submit.reference));
    let pressed = step(
        session,
        json!({"op": "fill_submit", "target": submit.reference}),
        audit,
    )
    .await?;
    events.extend(listed(&pressed["events"]));
    Ok(Stage::Filled(outcomes, fill_origins(&prepared)))
}

fn described(offers: &[&str]) -> String {
    if offers.is_empty() {
        "no sign-in field latch can tell".into()
    } else {
        format!("it asks for: {}", offers.join(", "))
    }
}

/// A second stage latch does not fill by itself: the first stage's values
/// are cleaned up, the agent is let back in, and the stage comes back as
/// the agent's own page with what a fill could use there.
async fn stage_ended(
    browsers: &Browsers,
    session: &mut Session,
    why: String,
    audit: &mut Map<String, Value>,
) -> Failure {
    let ended = || {
        Failure::new(
            code::needs_fields,
            format!(
                "latch submitted the first stage and stopped: {why}. Map this stage's fields in a new fill, or {}",
                super::handoff::to_owner(browsers.screen(), "signin")
            ),
        )
    };
    let mut failure = ended();
    let stopped = stop(session, ended(), audit).await;
    if stopped.code != "needs_fields" {
        return stopped;
    }
    let page = step(session, json!({"op": "observe"}), &mut Map::new()).await;
    let mut details = json!({"first_stage": "submitted"});
    if let Ok(page) = page {
        let inventory = step(
            session,
            json!({"op": "fill_inventory", "snapshot": page["snapshot"]}),
            &mut Map::new(),
        )
        .await;
        if let Ok(inventory) = inventory {
            let controls = controls_of(&inventory);
            details["candidates"] = json!(suggest::candidates(&controls));
            details["fill"] = offered(browsers, &inventory);
        }
        details["page"] = page;
    }
    failure.details = details;
    failure
}

/// After a fill that stopped with values possibly written: clears them, and
/// lets the agent back in only once that is confirmed; otherwise the
/// session stays paused, and that is the answer.
async fn stop(session: &mut Session, failure: Failure, audit: &mut Map<String, Value>) -> Failure {
    let cleaned = step(session, json!({"op": "fill_cleanup"}), audit).await;
    if cleaned.as_ref().is_ok_and(|c| c["clean"] == true) {
        return resume_after(session, failure, audit).await;
    }
    audit.insert("stopped_by".into(), json!(failure.code));
    stuck(&failure.code)
}

/// The session stays paused: values may still be on the page.
/// The events in an answer's `events`.
fn listed(events: &Value) -> Vec<Value> {
    events.as_array().cloned().unwrap_or_default()
}

/// The origins a fill's values went to, and the page's own.
fn fill_origins(prepared: &Value) -> Vec<String> {
    let mut origins = vec![
        prepared["top_origin"]
            .as_str()
            .unwrap_or("opaque")
            .to_string(),
    ];
    for field in prepared["fields"].as_array().into_iter().flatten() {
        for target in field["boxes"].as_array().into_iter().flatten() {
            origins.push(target["origin"].as_str().unwrap_or("opaque").to_string());
        }
    }
    origins
}

/// What of a fill's `events` the agent hears: only a request the site
/// refused, by its status, and only from an origin the fill's values went
/// to or the page itself is on. While a value is on the page, a dialog's
/// message, a new tab's address, a download's name, another site's origin
/// or a response's Retry-After may be what the page or the site made of
/// the value.
fn heard(events: Vec<Value>, origins: &[String]) -> Vec<Value> {
    events
        .into_iter()
        .filter(|event| {
            event["event"] == "http_error"
                && origins
                    .iter()
                    .any(|origin| event["origin"] == origin.as_str())
        })
        .map(|mut event| {
            if let Some(event) = event.as_object_mut() {
                event.remove("retry_after");
            }
            event
        })
        .collect()
}

fn stuck(why: &str) -> Failure {
    Failure::new(
        code::session_paused,
        format!(
            "the fill stopped ({why}) and latch could not confirm the filled values left the page; the session stays paused (close it to end it)"
        ),
    )
}

/// Lets the agent back in after a fill that stopped, then reports why. The
/// worker lets no one in while a value any fill put on the page may still
/// be there (an earlier fill's cleanup that was never confirmed): then the
/// session stays paused, and that is the answer.
async fn resume_after(
    session: &mut Session,
    failure: Failure,
    audit: &mut Map<String, Value>,
) -> Failure {
    match step(session, json!({"op": "fill_resume"}), audit).await {
        Err(refused) if refused.code == "session_paused" => {
            audit.insert("stopped_by".into(), json!(failure.code));
            stuck(&failure.code)
        }
        _ => failure,
    }
}

/// Checks every field's origins, then releases each value and sets it,
/// reshaped and split as its boxes need.
async fn release_and_set(
    browsers: &Browsers,
    session: &mut Session,
    item: &Item,
    prepared: &Value,
    checking: Option<&Checking>,
    first: Option<&[String]>,
    audit: &mut Map<String, Value>,
) -> Result<(), Failure> {
    let meta = item.meta();
    let top = prepared["top_origin"].as_str().unwrap_or("opaque");
    audit.insert("top_origin".into(), json!(top));
    let mut frame_origins: Vec<String> = Vec::new();
    let fields = prepared["fields"].as_array().cloned().unwrap_or_default();
    for field in &fields {
        for target in field["boxes"].as_array().into_iter().flatten() {
            let origin = target["origin"].as_str().unwrap_or("opaque");
            if !frame_origins.iter().any(|o| o == origin) {
                frame_origins.push(origin.to_string());
            }
            audit.insert("frame_origins".into(), json!(frame_origins));
            let (seen, page) = (browsers.origin_as(origin), browsers.origin_as(top));
            let (frame, page) = sites::allows(&meta, &seen, &page).map_err(|why| {
                let outcome = if first.is_some() {
                    "first stage submitted, password withheld"
                } else {
                    "nothing was filled"
                };
                let mut failure = Failure::new(code::origin_mismatch, format!("{outcome}: {why}"));
                failure.details = json!({"reason": why});
                if first.is_some() {
                    failure.details["first_stage"] = json!("submitted");
                }
                failure
            })?;
            // fill_origins lists the page first, followed by each field.
            if let Some([top, fields @ ..]) = first {
                let domain = |origin: &str| sites::site_of(&browsers.origin_as(origin));
                if domain(top).as_ref() != Some(&page.domain)
                    || !fields
                        .iter()
                        .any(|o| domain(o).as_ref() == Some(&frame.domain))
                {
                    return Err(Failure::new(
                        code::needs_fields,
                        "the page or password field changed sites".into(),
                    ));
                }
            }
            if let Some(Checking::Login(site)) = checking
                && *site != page.domain
            {
                return Err(Failure::new(
                    code::origin_mismatch,
                    "nothing was filled: the page changed sites after judgment".into(),
                ));
            }
            if let Some(Checking::Covered(within)) = checking
                && !within.iter().any(|o| o == origin)
            {
                return Err(Failure::new(
                    code::origin_mismatch,
                    "nothing was filled: a field is in a frame the checkout's card did not fill, so the checkout is closed; fill again to have it judged".into(),
                ));
            }
            if meta.kind == "note" && target["page_secret"] == true {
                return Err(Failure::new(
                    code::secret_field,
                    "a note fills only fields the page does not mark secret".into(),
                ));
            }
            if target["kind"] != "text" && target["kind"] != "select" {
                return Err(Failure::new(
                    code::wrong_target,
                    "a value goes into a text field or a list".into(),
                ));
            }
        }
    }
    audit.insert("released".into(), json!(true));
    let labels: Vec<&str> = fields
        .iter()
        .map(|field| field["field"].as_str().unwrap_or_default())
        .collect();
    for (at, field) in fields.iter().enumerate() {
        let label = labels[at];
        let boxes: Vec<Value> = field["boxes"].as_array().cloned().unwrap_or_default();
        let value = release(item, label)?;
        let value = shaped(label, value, &boxes[0])?;
        let pieces = if whole_in_each(&meta, label) {
            Some(vec![value.clone(); boxes.len()])
        } else {
            split(&value, &boxes)
        };
        let pieces = pieces.ok_or_else(|| {
            Failure::new(
                code::split_mismatch,
                format!(
                    "the {label} ({} characters) does not split into those {} boxes; nothing was filled",
                    value.chars().count(),
                    boxes.len()
                ),
            )
        })?;
        for (target, piece) in boxes.iter().zip(pieces) {
            let set = json!({"op": "set_value", "target": target["ref"], "value": piece,
                             "whole": (label == "otp" && boxes.len() > 1).then_some(&value),
                             "secret": suggest::secret_field(&meta, label),
                             "formatted": formatted(meta.kind, label)});
            let answer = step(session, set, audit).await?;
            // A value split across boxes must land whole in each one.
            let dropped = answer["dropped_breaks"] == true;
            if answer["held"] != true || dropped && boxes.len() > 1 {
                return Err(not_kept(
                    browsers,
                    &meta,
                    &labels,
                    at,
                    answer["page"].as_str(),
                ));
            }
            // Worth fixing in the vault, though the fill went through.
            if dropped {
                let fields = audit
                    .entry("dropped_line_breaks")
                    .or_insert_with(|| json!([]));
                if let Some(fields) = fields.as_array_mut()
                    && !fields.iter().any(|f| f == label)
                {
                    fields.push(json!(label));
                }
            }
        }
    }
    Ok(())
}

/// A fill stopped at field `labels[at]`, which the page did not keep as
/// latch typed it: what the page did (`page`, from the reader: cleared,
/// cut short, changed), what had gone in and what had not.
fn not_kept(
    browsers: &Browsers,
    meta: &crate::vault::item::Meta,
    labels: &[&str],
    at: usize,
    page: Option<&str>,
) -> Failure {
    let did = match page {
        Some("cleared") => "cleared it",
        Some("cut_short") => "kept only the start of it",
        _ => "changed it",
    };
    let list = |labels: &[&str]| match labels {
        [] => "none".to_string(),
        some => some.join(", "),
    };
    let next = if meta.kind == "login" {
        format!(
            "this site needs the owner: {}",
            super::handoff::to_owner(browsers.screen(), "signin")
        )
    } else {
        "tell the owner what the page did; latch can't fill it there".to_string()
    };
    Failure::new(
        code::needs_owner,
        format!(
            "the page did not keep the {} latch typed: it {did}. This stage was not submitted; filled before it, and cleared again: {}; not filled: {}. {next}",
            labels[at],
            list(&labels[..at]),
            list(&labels[at + 1..]),
        ),
    )
}

/// Whether a site may format field `label` of an item of `kind` as it
/// likes, so that the page keeps it whatever separators either side puts
/// in it: a card's number and expiry, which checkouts space and slash as
/// they please. Every other value stays as it is, a login's above all: a
/// username or password a page changed is no longer the account's.
fn formatted(kind: &str, label: &str) -> bool {
    kind == "card" && (label == "number" || label.starts_with("expiry"))
}

/// A field `item` lacks, refused with the fields it has.
fn no_such_field(item: &Item, label: &str) -> Failure {
    let held: Vec<String> = holding(&item.meta())["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|field| field["id"].as_str().map(str::to_string))
        .collect();
    Failure::new(
        code::no_such_field,
        format!(
            "item {} has no field {label:?}; its fields are {}",
            item.id,
            held.join(", ")
        ),
    )
}

/// One value out of the vault: a field, or for a login's `otp` the current
/// TOTP code, computed here from the stored key. Read from `item` as it
/// was loaded, never from the vault again: an edit since then, which the
/// confirmation never saw, gives none of its values to this fill.
fn release(item: &Item, label: &str) -> Result<String, Failure> {
    let missing = || no_such_field(item, label);
    if label == "otp" && item.meta().kind == "login" {
        let key = item
            .raw
            .login
            .as_ref()
            .and_then(|login| login.totp.as_deref());
        let key = key.filter(|key| !key.is_empty()).ok_or_else(missing)?;
        let params = totp::Params::parse(key).map_err(|why| Failure::new(code::bad_item, why))?;
        return Ok(params.current());
    }
    let value = classify::read(&item.raw, label).ok_or_else(missing)?;
    // An older latch kept a card's number as it was typed, spaces and all.
    if label == "number" && item.meta().kind == "card" {
        return Ok(crate::vault::item::card_digits(&value));
    }
    Ok(value)
}

/// A date reshaped to the field's own format (its placeholder or length,
/// or the label's usual shape); a two-digit year box gets two digits.
fn shaped(label: &str, value: String, field: &Value) -> Result<String, Failure> {
    if label == "expiry year" && field["max_length"].as_u64() == Some(2) && value.len() == 4 {
        return Ok(value[2..].to_string());
    }
    let Some(default) = dates::default_shape(label) else {
        return Ok(value);
    };
    let placeholder = field["placeholder"].as_str().unwrap_or("");
    let max_length = field["max_length"].as_u64().map(|n| n as u32);
    let pattern =
        dates::pattern_of(placeholder, max_length, label).unwrap_or_else(|| default.to_string());
    if pattern.is_empty() {
        return Ok(value);
    }
    dates::format(&value, &pattern).map_err(|_| {
        Failure::new(
            code::bad_item,
            format!("the stored {label} is not a date; correct it in the vault"),
        )
    })
}

/// A value across its boxes: whole into one; by each box's length when
/// those add up; one character each when the counts match. Otherwise none.
fn split(value: &str, boxes: &[Value]) -> Option<Vec<String>> {
    if boxes.len() == 1 {
        return Some(vec![value.to_string()]);
    }
    let chars: Vec<char> = value.chars().collect();
    let lengths: Option<Vec<usize>> = boxes
        .iter()
        .map(|b| b["max_length"].as_u64().map(|n| n as usize))
        .collect();
    if let Some(lengths) = lengths
        && lengths.iter().sum::<usize>() == chars.len()
    {
        let mut at = 0;
        return Some(
            lengths
                .iter()
                .map(|n| {
                    let piece: String = chars[at..at + n].iter().collect();
                    at += n;
                    piece
                })
                .collect(),
        );
    }
    (chars.len() == boxes.len()).then(|| chars.iter().map(|c| c.to_string()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::item::{Custom, LOGIN, Raw};

    /// A sign-in the page kept points the agent at the engine it is not on,
    /// once, by the name `open --engine` takes. Any other kept submit (a
    /// card's, which may have paid) is never to be sent again.
    #[test]
    fn a_kept_submit_retries_a_login_once_on_the_other_engine_and_nothing_else() {
        for (engine, other) in [("cft", "camoufox"), ("camoufox", "chrome")] {
            let next = kept("login", engine);
            assert!(next.contains(&format!("`open --engine {other}`")), "{next}");
            assert!(next.contains("retry once"), "{next}");
            assert!(next.contains("may not have gone through"), "{next}");
        }
        for kind in ["card", "identity", "note"] {
            let next = kept(kind, "cft");
            assert!(
                !next.contains("--engine") && !next.contains("retry"),
                "{next}"
            );
            assert!(next.contains("don't submit again"), "{next}");
            assert!(next.contains("ask the owner"), "{next}");
        }
    }

    /// The resume's events go through the same filter as the presses' and
    /// the cleanup's: a page's dialog, another site's refusal and any
    /// Retry-After stay out, whichever part of the fill heard them.
    #[test]
    fn a_fill_answers_only_the_refusals_of_its_own_sites() {
        let site = "https://login.shop.example".to_string();
        let refused = |origin: &str| {
            json!({"event": "http_error", "tab": "t1", "status": 429,
                   "origin": origin, "retry_after": "482913"})
        };
        let dialog = json!({"event": "dialog", "tab": "t1", "kind": "alert", "message": "made-up-pass-31c9"});
        let mut answer = Map::new();
        answer.insert(
            "events".into(),
            json!([
                dialog.clone(),
                refused(&site),
                refused("https://elsewhere.example")
            ]),
        );
        answer_events(
            &mut answer,
            vec![dialog, refused(&site)],
            std::slice::from_ref(&site),
        );
        let only = json!({"event": "http_error", "tab": "t1", "status": 429, "origin": site});
        assert_eq!(answer["events"], json!([only.clone(), only]));

        // Nothing heard: no `events` at all, not the resume's own.
        let mut answer = Map::new();
        answer.insert("events".into(), json!([{"event": "new_tab", "tab": "t2", "url": "https://x.example/?p=made-up-pass-31c9"}]));
        answer_events(&mut answer, Vec::new(), &[site]);
        assert!(answer.get("events").is_none());
    }

    /// Values come from the item as loaded: one no vault holds any more,
    /// or holds edited, still gives its own.
    #[test]
    fn a_fill_releases_the_values_of_the_item_it_loaded() {
        let values = [
            ("username", "ada@example.com"),
            ("password", "made-up-pass-31c9"),
            ("totp", "JBSWY3DPEHPK3PXP"),
        ]
        .map(|(label, value)| (label.to_string(), value.to_string()));
        let item = Item {
            id: "v9".into(),
            revision: 3,
            sites: vec!["example.com".into()],
            other_top_sites: vec![],
            raw: Raw::from_labels(LOGIN, "Example", &values).unwrap(),
        };
        assert_eq!(release(&item, "password").unwrap(), "made-up-pass-31c9");
        let code = release(&item, "otp").unwrap();
        assert!(code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(release(&item, "notes").unwrap_err().code, "no_such_field");
    }

    #[test]
    fn only_a_username_fill_goes_on_to_the_password_stage() {
        let mut raw = Raw::from_labels(
            LOGIN,
            "Shop",
            &[
                ("username".into(), "ada@shop.example".into()),
                ("password".into(), "made-up".into()),
            ],
        )
        .unwrap();
        raw.fields.push(Custom {
            name: Some("account number".into()),
            value: Some("1234".into()),
            kind: 0,
            linked_id: None,
        });
        let meta = Item {
            id: "v1".into(),
            revision: 1,
            sites: vec!["shop.example".into()],
            other_top_sites: vec![],
            raw,
        }
        .meta();
        let plan = |label: &str| Plan {
            fields: vec![(label.to_string(), vec!["e1".to_string()])],
            press: Some("e2".into()),
        };
        assert!(plan("username").identifier_stage(&meta));
        assert!(plan("email").identifier_stage(&meta));
        assert!(!plan("account number").identifier_stage(&meta));
        assert!(!plan("otp").identifier_stage(&meta));
    }

    /// A login's password in two boxes goes only into password inputs of one
    /// form: a text box, another form, another frame or no form refuses it.
    #[test]
    fn a_password_in_two_boxes_goes_only_into_password_inputs_of_one_form() {
        let meta = Item {
            id: "v1".into(),
            revision: 1,
            sites: vec!["shop.example".into()],
            other_top_sites: vec![],
            raw: Raw::from_labels(
                LOGIN,
                "Shop",
                &[
                    ("username".into(), "ada".into()),
                    ("password".into(), "made-up".into()),
                ],
            )
            .unwrap(),
        }
        .meta();
        let pw = |reference: &str, kind: &str, frame: &str, form: i64| {
            json!({"ref": reference, "frame": frame, "origin": "https://shop.example",
                   "tag": "input", "type": kind, "autocomplete": "", "form": form})
        };
        let prepared = |second: Value| {
            json!({"fields": [{"field": "password",
                               "boxes": [pw("e1", "password", "f0", 0), second]}]})
        };
        assert_eq!(
            checked(&meta, &prepared(pw("e2", "password", "f0", 0)))
                .unwrap()
                .len(),
            2
        );
        // Any other field splits across its boxes: no same-form rule.
        let split = json!({"fields": [{"field": "username",
            "boxes": [pw("e1", "text", "f0", 0), pw("e2", "text", "f0", 1)]}]});
        assert_eq!(checked(&meta, &split).unwrap().len(), 2);
        for (second, why) in [
            (pw("e2", "text", "f0", 0), "not a password input"),
            (pw("e2", "password", "f0", 1), "not in the same form"),
            (pw("e2", "password", "f1", 0), "not in the same form"),
            (pw("e2", "password", "f0", -1), "not in the same form"),
        ] {
            let refused = checked(&meta, &prepared(second)).unwrap_err();
            assert_eq!(refused.code, "bad_target");
            assert!(refused.message.contains(why), "{}", refused.message);
        }
    }

    #[test]
    fn values_split_by_box_length_or_one_character_each() {
        let four = json!({"max_length": 4});
        assert_eq!(
            split(
                "4111111111111111",
                &[four.clone(), four.clone(), four.clone(), four]
            )
            .unwrap(),
            ["4111", "1111", "1111", "1111"]
        );
        let unbounded = json!({"max_length": null});
        assert_eq!(
            split("123456", &vec![unbounded.clone(); 6]).unwrap(),
            ["1", "2", "3", "4", "5", "6"]
        );
        assert!(split("12345", &vec![unbounded; 6]).is_none());
        assert_eq!(split("whole", &[json!({})]).unwrap(), ["whole"]);
    }

    #[test]
    fn dates_take_the_fields_own_shape() {
        let field = |placeholder: &str, max: Option<u64>| json!({"placeholder": placeholder, "max_length": max});
        assert_eq!(
            shaped("expiry", "2031-04".into(), &field("MM / YY", None)).unwrap(),
            "04 / 31"
        );
        assert_eq!(
            shaped("expiry", "2031-04".into(), &field("", Some(7))).unwrap(),
            "04/2031"
        );
        assert_eq!(
            shaped("expiry", "2031-04".into(), &field("", None)).unwrap(),
            "04/31"
        );
        assert_eq!(
            shaped("date of birth", "1984-11-09".into(), &field("", None)).unwrap(),
            "1984-11-09"
        );
        assert_eq!(
            shaped(
                "date of birth",
                "1984-11-09".into(),
                &field("mm/dd/yyyy", None)
            )
            .unwrap(),
            "11/09/1984"
        );
        assert_eq!(
            shaped("expiry year", "2031".into(), &field("YY", Some(2))).unwrap(),
            "31"
        );
        assert_eq!(
            shaped("number", "4111".into(), &field("", None)).unwrap(),
            "4111"
        );
    }
}
