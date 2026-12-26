//! The host's vault commands, shared by owner devices and local management.
//! Agents get exit 4, but for a list, a login's phone link and a created
//! login. Store transactions use a file lock across processes.
//!
//! The audit records which item and kind, never a value.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::transport::{RecvStream, SendStream};
use serde_json::{Map, Value, json};

use super::import;
use super::item::{Item, Raw, kind_code};
use super::link::{self, Here};
use super::store::{Applied, Backend, OwnStore};
use super::sync::{State, Switch};
use crate::failure::{Failure, code};
use crate::serve::Done;
use crate::wire::{self, Response};

/// How long a previewed import waits for the owner's pick; past it, or
/// when the owner's connection drops, the export is dropped unsaved.
const PICK_WITHIN: Duration = Duration::from_secs(15 * 60);

/// The host's vault location and open phone links.
pub struct Vault {
    dir: PathBuf,
    /// Open phone links, by the sha256 of their code (see `link.rs`).
    pub(super) links: Mutex<HashMap<String, super::link::Request>>,
}

impl Vault {
    pub fn new(dir: PathBuf) -> Arc<Vault> {
        Arc::new(Vault {
            dir,
            links: Mutex::new(HashMap::new()),
        })
    }

    /// Every item's metadata, without creating a vault where none exists.
    pub fn list_if_present(&self) -> Vec<super::item::Meta> {
        if !self.dir.join("vault.json").exists() {
            return Vec::new();
        }
        self.with(|store| Ok(store.list())).unwrap_or_default()
    }

    /// Opens the current store and runs `f` under the shared file lock.
    pub fn with<T>(
        &self,
        f: impl FnOnce(&mut OwnStore) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        // Lock a stable sidecar: vault.json itself is replaced atomically on save.
        let path = self.dir.join("vault.lock");
        let io = |err| Failure::new(code::vault_failed, format!("{}: {err}", path.display()));
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(io)?;
        lock.lock().map_err(io)?;
        let mut store = OwnStore::open(&self.dir)?;
        store.keep_uids()?;
        f(&mut store)
    }
}

/// `vault`: one owner command, or an agent's list. `kind` is the caller's
/// kind as Plow says.
pub async fn run(
    vault: &Vault,
    here: &Here,
    kind: &str,
    args: Value,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Done {
    let command = args["command"].as_str().unwrap_or_default().to_string();
    let mut audit = Map::new();
    audit.insert("command".into(), json!(command));
    // The gatekeeper has judged an agent's list or link before it gets here.
    match (kind, command.as_str()) {
        ("agent", "list") => {
            return done(vault.with(|store| Ok(for_agent(&store.list()))), audit);
        }
        // An agent asks the owner for a login, never another kind of item.
        ("agent", "link") if args["kind"] != "login" => {
            let failure = Failure::new(
                code::owner_only,
                "an agent's phone link asks only for a login (--kind login)".into(),
            );
            return done(Err(failure), audit);
        }
        ("agent", "link") => return done(link::open(vault, here, &args, true, &mut audit), audit),
        ("agent", "create") => return done(create(vault, &args, &mut audit), audit),
        (_, "link_state") => return done(link::state(vault, &args, &mut audit), audit),
        _ => {}
    }
    if let Err(failure) = owner_only(kind) {
        return done(Err(failure), audit);
    }
    let result = match command.as_str() {
        "link" => link::open(vault, here, &args, false, &mut audit),
        "import" => import(vault, &args, send, recv, &mut audit).await,
        _ => manage(vault, &args, &mut audit),
    };
    done(result, audit)
}

/// Whether a vault holding `state` syncs with the owner's
/// other hosts: as the owner switched this host (`own` is its key), and
/// otherwise only on a macOS latch that keeps its vault key in the
/// Keychain. A host that does not neither sends nor takes the owner's items.
/// The gate's test build (`fake-gog`, which a release refuses) lets a test
/// treat a host that has no Keychain as such a Mac.
pub fn syncs(state: &State, own: &str) -> bool {
    state.switch(own).unwrap_or_else(|| {
        #[cfg(feature = "fake-gog")]
        if std::env::var_os("LATCH_TEST_SYNC").is_some() {
            return true;
        }
        crate::secrets::uses_keychain()
    })
}

impl Vault {
    /// Whether this vault syncs now (see `syncs`); never creates a vault.
    pub fn syncing(&self, own: &str) -> Result<bool, Failure> {
        if !self.dir.join("vault.json").exists() {
            return Ok(syncs(&State::default(), own));
        }
        self.with(|store| Ok(syncs(store.state(), own)))
    }

    /// Before any item moves between this host (`own`) and the owner's host
    /// `peer`, whichever asked: takes in the owner's switches `peer` holds
    /// (`hosts`, never an item), then refuses if the owner switched `peer`
    /// off or this host does not sync. So the latest switch decides, on both
    /// sides, before a state is taken or sent.
    pub fn admit(
        &self,
        store: &mut OwnStore,
        peer: &str,
        own: &str,
        hosts: Vec<Switch>,
    ) -> Result<(), Failure> {
        store.apply(State {
            hosts,
            ..State::default()
        })?;
        let off = |message: &str| Err(Failure::new(code::sync_off, message.into()));
        if store.state().switch(peer) == Some(false) {
            return off("the owner turned vault sync off for that host");
        }
        if !syncs(store.state(), own) {
            return off(
                "this host's vault does not sync: a Mac that keeps its vault key in the Keychain does, and any other host once the owner runs `latch vault sync HOST --on`",
            );
        }
        Ok(())
    }
}

/// `sync`, from the owner's host `caller` to this one, `own`: answers with
/// this vault's whole state, and first merges in the caller's, when it
/// sends one. The caller's first ask carries only the owner's switches, so
/// a host that does not sync, or that the owner switched off, refuses
/// before any item leaves either side (see `Vault::admit`).
pub fn sync(
    vault: &Vault,
    kind: &str,
    caller: &str,
    own: &str,
    args: &Value,
) -> Result<(Value, Applied), Failure> {
    owner_only(kind)?;
    let bad = |_| Failure::new(code::bad_arguments, "the vault state is not valid".into());
    let theirs: Option<State> = serde_json::from_value(args["state"].clone()).map_err(bad)?;
    let hosts: Vec<Switch> = match &theirs {
        Some(theirs) => theirs.hosts.clone(),
        None => serde_json::from_value(args["hosts"].clone()).map_err(bad)?,
    };
    vault.with(|store| {
        vault.admit(store, caller, own, hosts)?;
        let applied = match theirs {
            Some(theirs) => store.apply(theirs)?,
            None => Applied::default(),
        };
        Ok((json!({"state": store.state()}), applied))
    })
}

/// Non-streaming management, after the caller has passed the owner check.
pub(super) fn manage(
    vault: &Vault,
    args: &Value,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    match args["command"].as_str().unwrap_or_default() {
        "list" => vault.with(|store| Ok(json!({"items": store.list()}))),
        "show" => show(vault, args, audit),
        "add" => add(vault, args, audit),
        "create" => create(vault, args, audit),
        "edit" => edit(vault, args, audit),
        "remove" => remove(vault, args, audit),
        "switch" => switch(vault, args, audit),
        command => Err(Failure::new(
            code::bad_command,
            format!("unknown vault command {command:?}"),
        )),
    }
}

/// Sets whether the owner's host `key` gets this vault. The audit gets the
/// key and the switch.
fn switch(vault: &Vault, args: &Value, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
    let (Some(key), Some(on)) = (args["key"].as_str(), args["on"].as_bool()) else {
        return Err(Failure::new(
            code::bad_arguments,
            "switch needs the host's key and on".into(),
        ));
    };
    audit.insert("key".into(), json!(key));
    audit.insert("on".into(), json!(on));
    vault.with(|store| store.switch(key, on))?;
    Ok(json!({"key": key, "on": on}))
}

/// How an agent signs in with a login the owner saved, or pays with a card.
const SIGN_IN: &str = "To sign in with a login, run `latch browser fill` without --item on its site's sign-in page (`latch skill`, \"Signing in\"); at a checkout, `observe` lists the cards under `fill.items` and `fill --item` takes one";

/// The vault as an agent sees it: each item's id, kind, title, a login's
/// username and saved sites, never a secret value, and how to use one.
fn for_agent(items: &[super::item::Meta]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|meta| {
            let mut row = json!({"item": meta.item, "kind": meta.kind, "title": meta.title, "sites": meta.sites});
            if let Some(username) = &meta.username {
                row["username"] = json!(username);
            }
            row
        })
        .collect();
    json!({"items": items, "next": SIGN_IN})
}

/// Only the owner's own devices may use the vault's commands, but for an
/// agent's list, phone link and created login; an agent's key, whoever's agent, gets exit
/// 4, and how to sign in without them.
pub(super) fn owner_only(kind: &str) -> Result<(), Failure> {
    if kind == "device" {
        return Ok(());
    }
    Err(Failure::new(
        code::owner_only,
        format!(
            "the vault takes commands from the owner's own devices only, but for an agent's `latch vault list --host HOST`: each item's id, title, a login's username and saved sites, `latch vault link --kind login`, which asks the owner to type a login on their phone, and `latch vault create --kind login`, which makes a login to sign up with on the owner's ask. {SIGN_IN}"
        ),
    ))
}

pub(crate) fn done(result: Result<Value, Failure>, audit: Map<String, Value>) -> Done {
    match result {
        Ok(value) => Done {
            response: Response::Ok(value),
            audit_args: Value::Object(audit),
            outcome: "ok".into(),
        },
        Err(failure) => Done {
            outcome: failure.code.clone(),
            response: Response::error(&failure),
            audit_args: Value::Object(audit),
        },
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// The item `args` describes (kind, title, sites, values by label), not
/// yet checked.
pub(super) fn item_from(args: &Value) -> Result<Item, Failure> {
    let bad = |message: String| Failure::new(code::bad_item, message);
    let kind = args["kind"]
        .as_str()
        .and_then(kind_code)
        .ok_or_else(|| bad("--kind is login, card, identity or note".into()))?;
    let title = args["title"].as_str().unwrap_or_default();
    let values: Vec<(String, String)> = args["values"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(label, value)| Some((label.clone(), value.as_str()?.to_string())))
        .collect();
    let raw = Raw::from_labels(kind, title, &values).map_err(bad)?;
    Ok(Item {
        id: String::new(),
        revision: 0,
        sites: strings(&args["sites"]),
        other_top_sites: strings(&args["other_top_sites"]),
        raw,
    })
}

pub(super) fn add(
    vault: &Vault,
    args: &Value,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    let item = item_from(args)?;
    let meta = vault.with(|store| store.add(item))?;
    audit.insert("item".into(), json!(meta.item));
    audit.insert("kind".into(), json!(meta.kind));
    audit.insert("revision".into(), json!(meta.revision));
    Ok(json!({"item": meta}))
}

/// The default, shortest and longest password `create` makes.
pub const PASSWORD_LENGTH: (usize, usize, usize) = (24, 12, 64);
/// The symbols a made password may use: none a site commonly mangles
/// (quotes, spaces, backslashes, angle brackets, ampersands).
const SYMBOLS: &str = "!#$%*+-.:=?@^_~";

/// Saves a new login whose password the host makes: the answer and the
/// audit name the item, never the password, which leaves the vault only
/// by a fill or the Mac app's Show. The caller gives its title, sites and
/// username alone.
pub(super) fn create(
    vault: &Vault,
    args: &Value,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    let bad = |message: &str| Failure::new(code::bad_item, message.into());
    if args["kind"] != "login" {
        return Err(bad("create makes a login (--kind login)"));
    }
    if args["sites"].as_array().map_or(0, Vec::len) != 1 {
        return Err(bad(
            "create makes a login for one site (--site), where it signs up",
        ));
    }
    let (default, shortest, longest) = PASSWORD_LENGTH;
    let length = match &args["length"] {
        Value::Null => default,
        given => given.as_u64().map_or(0, |n| n as usize),
    };
    if !(shortest..=longest).contains(&length) {
        return Err(bad(&format!(
            "--length is {shortest} to {longest} characters"
        )));
    }
    let values = args["values"].as_object().cloned().unwrap_or_default();
    if values.keys().any(|label| label != "username") {
        return Err(bad(
            "create takes no value but a username: the host makes the password",
        ));
    }
    let password = generate(length, args["symbols"] != false);
    let mut values = Value::Object(values);
    values["password"] = json!(password);
    let item = json!({"kind": "login", "title": args["title"], "sites": args["sites"],
                      "values": values});
    let meta = vault.with(|store| store.add(item_from(&item)?))?;
    let mut made = json!({"item": meta.item, "kind": meta.kind, "title": meta.title,
                          "sites": meta.sites});
    audit.extend(made.as_object().unwrap().clone());
    audit.insert("username".into(), json!(meta.username));
    audit.insert("revision".into(), json!(meta.revision));
    made["next"] = json!(FILL_NEW);
    Ok(made)
}

/// How an agent uses a login it just created.
const FILL_NEW: &str = "Fill the sign-up form with this login: `latch browser fill --item ID --field username=eN --field password=eN,eN --press eN`, the password into both its boxes; you never see it";

/// A password of `length` characters drawn uniformly from letters, digits
/// and, with `symbols`, `SYMBOLS`, holding at least one of each class.
fn generate(length: usize, symbols: bool) -> String {
    let mut classes = vec![
        "abcdefghijklmnopqrstuvwxyz",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
        "0123456789",
    ];
    if symbols {
        classes.push(SYMBOLS);
    }
    let alphabet: Vec<char> = classes.concat().chars().collect();
    loop {
        let password: String = (0..length)
            .map(|_| alphabet[rand::random_range(0..alphabet.len())])
            .collect();
        if classes
            .iter()
            .all(|class| password.chars().any(|c| class.contains(c)))
        {
            return password;
        }
    }
}

/// Changes an item at its current revision: the title, the sites (each
/// list given replaces the old one) and fields by label, where an empty
/// value clears the field. The kind never changes. The audit gets the
/// names of the fields that changed, never a value.
pub fn edit(vault: &Vault, args: &Value, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
    let bad = |message: String| Failure::new(code::bad_item, message);
    let (Some(id), Some(revision)) = (args["item"].as_str(), args["revision"].as_u64()) else {
        return Err(Failure::new(
            code::bad_arguments,
            "edit needs the item and its revision".into(),
        ));
    };
    audit.insert("item".into(), json!(id));
    let values: Vec<(String, String)> = args["values"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(label, value)| Some((label.clone(), value.as_str()?.to_string())))
        .collect();
    let (meta, changed) = vault.with(|store| {
        let current = store
            .item(id)
            .ok_or_else(|| Failure::new(code::no_such_item, format!("there is no item {id}")))?;
        if let Some(kind) = args["kind"].as_str()
            && kind_code(kind) != Some(current.raw.kind)
        {
            return Err(bad("an item's kind can't change".into()));
        }
        let mut edited = current.clone();
        if let Some(title) = args["title"].as_str() {
            edited.raw.name = title.to_string();
        }
        if args["sites"].is_array() {
            edited.sites = strings(&args["sites"]);
        }
        if args["other_top_sites"].is_array() {
            edited.other_top_sites = strings(&args["other_top_sites"]);
        }
        for (label, value) in &values {
            edited.raw.set(label, value).map_err(bad)?;
        }
        edited.validate()?;
        let mut changed = Vec::new();
        if edited.raw.name != current.raw.name {
            changed.push("title".to_string());
        }
        if edited.sites != current.sites {
            changed.push("sites".to_string());
        }
        if edited.other_top_sites != current.other_top_sites {
            changed.push("other_top_sites".to_string());
        }
        for (label, _) in &values {
            if edited.raw.get(label) != current.raw.get(label) && !changed.contains(label) {
                changed.push(label.clone());
            }
        }
        Ok((store.update(edited, revision)?, changed))
    })?;
    audit.insert("kind".into(), json!(meta.kind));
    audit.insert("changed".into(), json!(changed));
    audit.insert("revision".into(), json!(meta.revision));
    Ok(json!({"item": meta, "changed": changed}))
}

/// One item's metadata and the values of its fields the classifier does
/// not hold secret, by label; a secret field is in the metadata's
/// `fields`, never here.
fn show(vault: &Vault, args: &Value, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
    let id = args["item"].as_str().unwrap_or_default();
    audit.insert("item".into(), json!(id));
    let item = vault.with(|store| {
        store
            .item(id)
            .ok_or_else(|| Failure::new(code::no_such_item, format!("there is no item {id}")))
    })?;
    let meta = item.meta();
    let values: Map<String, Value> = meta
        .fields
        .iter()
        .filter(|field| !field.hidden)
        .filter_map(|field| {
            let value = super::classify::read(&item.raw, &field.label)?;
            Some((field.label.clone(), json!(value)))
        })
        .collect();
    let editable: Vec<_> = meta
        .fields
        .iter()
        .filter(|f| f.custom && f.hidden && matches!(item.raw.custom_index(&f.label), Ok(Some(_))))
        .map(|f| &f.label)
        .collect();
    Ok(json!({"item": meta, "values": values, "editable_secrets": editable}))
}

fn remove(vault: &Vault, args: &Value, audit: &mut Map<String, Value>) -> Result<Value, Failure> {
    let (Some(item), Some(revision)) = (args["item"].as_str(), args["revision"].as_u64()) else {
        return Err(Failure::new(
            code::bad_arguments,
            "remove needs the item and its revision".into(),
        ));
    };
    audit.insert("item".into(), json!(item));
    audit.insert("revision".into(), json!(revision));
    vault.with(|store| store.remove(item, revision))?;
    Ok(json!({"removed": item}))
}

fn lost() -> Failure {
    Failure::new(
        code::connection_lost,
        "the import broke off; nothing was saved".into(),
    )
}

/// An export sent on the stream after the host's go-ahead, which names the
/// 1Password vaults `args` keeps it to (all if none), parsed, kept to them
/// and marked against the vault.
async fn receive(
    vault: &Vault,
    args: &Value,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Result<import::Parsed, Failure> {
    let size = args["size"]
        .as_u64()
        .ok_or_else(|| Failure::new(code::bad_arguments, "the export's size is missing".into()))?;
    if size > 300 * 1024 * 1024 {
        return Err(Failure::new(
            code::file_too_large,
            "that export is too large".into(),
        ));
    }
    let vaults: Vec<String> = args["vaults"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    wire::write_frame(send, &frame(json!({"vaults": vaults})))
        .await
        .map_err(|_| lost())?;
    let mut bytes = Vec::with_capacity(size as usize);
    wire::copy(recv, &mut bytes, size)
        .await
        .map_err(|_| lost())?;
    let mut parsed = import::parse(&bytes)?;
    drop(bytes);
    import::keep_vaults(&mut parsed, &vaults)?;
    vault.with(|store| import::mark_against(store, &mut parsed))?;
    Ok(parsed)
}

fn frame(value: Value) -> Vec<u8> {
    serde_json::to_vec(&Response::Ok(value)).expect("serializes")
}

/// `preview`: what an export sent on the stream holds, as `import` shows
/// it. It changes nothing, so serve answers it unaudited, as a rules
/// preview; the export is dropped as soon as it is answered.
pub async fn preview(
    vault: &Vault,
    kind: &str,
    args: &Value,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Response {
    let previewed = async {
        owner_only(kind)?;
        let parsed = receive(vault, args, send, recv).await?;
        Ok(json!({"preview": import::preview(&parsed)}))
    };
    match previewed.await {
        Ok(answer) => Response::Ok(answer),
        Err(failure) => Response::error(&failure),
    }
}

/// One import on one stream: the host's go-ahead, the export's bytes,
/// the preview, the owner's picks, then the outcome. The export lives only
/// while this runs.
async fn import(
    vault: &Vault,
    args: &Value,
    send: &mut SendStream,
    recv: &mut RecvStream,
    audit: &mut Map<String, Value>,
) -> Result<Value, Failure> {
    let mut parsed = receive(vault, args, send, recv).await?;
    audit.insert("source".into(), json!(parsed.source));
    audit.insert("rows".into(), json!(parsed.items.len()));
    wire::write_frame(send, &frame(json!({"preview": import::preview(&parsed)})))
        .await
        .map_err(|_| lost())?;
    let picked = match tokio::time::timeout(PICK_WITHIN, wire::read_frame(recv)).await {
        Ok(Ok(json)) => serde_json::from_slice::<Value>(&json).map_err(|_| lost())?,
        Ok(Err(_)) => return Err(lost()),
        Err(_) => {
            return Err(Failure::new(
                code::import_expired,
                "no pick came in time; nothing was saved; run `latch vault import` again".into(),
            ));
        }
    };
    let picks: Vec<usize> = picked["picks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_u64().map(|p| p as usize))
        .collect();
    let outcome = vault.with(|store| match picked["expect"].as_str() {
        Some(expect) => import::commit_expecting(store, &mut parsed, &picks, expect),
        None => Ok(import::commit(store, &parsed, &picks)),
    })?;
    audit.insert("picked".into(), json!(picks.len()));
    audit.insert(
        "result".into(),
        json!({"saved": outcome.saved, "updated": outcome.updated, "duplicates": outcome.duplicates, "failed": outcome.failed.len()}),
    );
    Ok(json!(outcome))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure::Exit;

    #[test]
    fn a_named_login_secret_is_hidden_and_replaced_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        let mut audit = Map::new();
        let login = json!({"kind":"login","title":"Shop","sites":["shop.example"]});
        add(&vault, &login, &mut audit).unwrap();
        for (revision, value) in [(1, "0123"), (2, "4567"), (3, "")] {
            let args = json!({"item":"v1","revision":revision,"values":{"custom:PIN":value}});
            let edited = edit(&vault, &args, &mut audit).unwrap();
            assert_eq!(edited["changed"], json!(["custom:PIN"]));
            let shown = show(&vault, &json!({"item":"v1"}), &mut audit).unwrap();
            assert_eq!(shown["values"], json!({}));
            if value.is_empty() {
                assert_eq!(shown["item"]["fields"], json!([]));
            } else {
                assert_eq!(shown["editable_secrets"], json!(["PIN"]));
                assert_eq!(shown["item"]["fields"][0]["hidden"], true);
                assert_eq!(vault.with(|s| s.release("v1", "PIN")).unwrap(), value);
                assert!(!json!([edited, shown, audit]).to_string().contains(value));
            }
        }
        // A null imported text field is absent from metadata but still owns its name.
        let mut imported = item_from(&login).unwrap();
        imported.raw.set("custom:PIN", "1234").unwrap();
        imported.raw.fields.push(super::super::item::Custom {
            name: Some("PIN".into()),
            ..Default::default()
        });
        vault.with(|s| s.add(imported)).unwrap();
        let shown = show(&vault, &json!({"item":"v2"}), &mut audit).unwrap();
        assert_eq!(shown["editable_secrets"], json!([]));
        for name in ["", "otp", "username", "user", "notes", "custom:PIN"] {
            let label = format!("custom:{name}");
            let args = json!({"item":"v1","revision":4,"values":{label:"1234"}});
            assert_eq!(
                edit(&vault, &args, &mut audit).unwrap_err().code,
                "bad_item"
            );
        }
    }

    #[test]
    fn an_edit_changes_what_it_names_at_its_revision_and_audits_only_names() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        let mut audit = Map::new();
        add(
            &vault,
            &json!({"kind": "login", "title": "Shop", "sites": ["shop.example"],
                    "values": {"username": "ada", "password": "made-up-old-4j2x"}}),
            &mut audit,
        )
        .unwrap();
        let mut audit = Map::new();
        let edited = edit(
            &vault,
            &json!({"item": "v1", "revision": 1, "title": "Shop (new)",
                    "sites": ["www.shop.example", "shop-pay.example"],
                    "values": {"username": "ada", "password": "made-up-new-8q7w",
                               "totp": "JBSWY3DPEHPK3PXP"}}),
            &mut audit,
        )
        .unwrap();
        assert_eq!(
            edited["changed"],
            json!(["title", "sites", "password", "totp"])
        );
        assert_eq!(edited["item"]["revision"], 2);
        assert_eq!(
            edited["item"]["sites"],
            json!(["shop.example", "shop-pay.example"])
        );
        assert_eq!(
            Value::Object(audit.clone()),
            json!({"item": "v1", "kind": "login", "revision": 2,
                   "changed": ["title", "sites", "password", "totp"]})
        );
        for shown in [edited.to_string(), Value::Object(audit).to_string()] {
            for value in ["made-up-old-4j2x", "made-up-new-8q7w", "JBSWY3DPEHPK3PXP"] {
                assert!(!shown.contains(value), "{value} in {shown}");
            }
        }
        let release = |label| vault.with(|s| s.release("v1", label)).unwrap();
        assert_eq!(release("password"), "made-up-new-8q7w");
        assert_eq!(release("totp"), "JBSWY3DPEHPK3PXP");

        let refused = |args: Value| edit(&vault, &args, &mut Map::new()).unwrap_err();
        let stale = refused(json!({"item": "v1", "revision": 1, "title": "Again"}));
        assert_eq!(
            (stale.exit, stale.code.as_str()),
            (Exit::Denied, "stale_revision")
        );
        let kind = refused(json!({"item": "v1", "revision": 2, "kind": "card"}));
        assert_eq!(kind.code, "bad_item");
        assert!(kind.message.contains("kind can't change"));
        assert_eq!(
            refused(json!({"item": "v1", "revision": 2, "values": {"code": "1"}})).code,
            "bad_item"
        );
        // A login keeps a site.
        assert_eq!(
            refused(json!({"item": "v1", "revision": 2, "sites": []})).code,
            "bad_item"
        );
        // Nothing refused changed the item.
        let meta = vault.with(|s| Ok(s.list())).unwrap();
        assert_eq!(
            (meta[0].revision, meta[0].title.as_str()),
            (2, "Shop (new)")
        );
    }

    #[test]
    fn a_created_login_gets_a_generated_password_no_answer_or_audit_shows() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        let create = |extra: Value| {
            let mut args = json!({"command": "create", "kind": "login", "title": "Shop",
                                  "sites": ["shop.example"], "values": {"username": "ada"}});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let mut audit = Map::new();
            create(&vault, &args, &mut audit).map(|answer| (answer, audit))
        };
        let symbol = |c: char| c.is_ascii_punctuation();
        for (extra, length, symbols) in [
            (json!({}), 24, true),
            (json!({"length": 12}), 12, true),
            (json!({"length": 64, "symbols": false}), 64, false),
        ] {
            let (answer, audit) = create(extra.clone()).unwrap();
            let item = answer["item"].as_str().unwrap();
            assert_eq!(answer["kind"], "login", "{answer}");
            assert_eq!(answer["sites"], json!(["shop.example"]), "{answer}");
            let password = vault.with(|s| s.release(item, "password")).unwrap();
            assert_eq!(password.chars().count(), length, "{extra}");
            assert!(password.chars().any(|c| c.is_ascii_lowercase()), "{extra}");
            assert!(password.chars().any(|c| c.is_ascii_uppercase()), "{extra}");
            assert!(password.chars().any(|c| c.is_ascii_digit()), "{extra}");
            assert_eq!(password.chars().any(symbol), symbols, "{extra}");
            assert!(password.chars().all(|c| c.is_ascii_graphic()), "{extra}");
            assert_eq!(vault.with(|s| s.release(item, "username")).unwrap(), "ada");
            for shown in [answer.to_string(), Value::Object(audit).to_string()] {
                assert!(!shown.contains(&password), "the password is in {shown}");
            }
        }

        // Only a login for one site, at a whole length between 12 and 64,
        // with no value of the caller's own but its username: a second site
        // would let its password be filled somewhere it was never made for.
        for extra in [
            json!({"kind": "note"}),
            json!({"sites": ["shop.example", "elsewhere.example"]}),
            json!({"length": 11}),
            json!({"length": 65}),
            json!({"length": -1}),
            json!({"length": "24"}),
            json!({"values": {"username": "ada", "password": "chosen-by-the-caller"}}),
        ] {
            let refused = create(extra.clone()).unwrap_err();
            assert_eq!(refused.code, "bad_item", "{extra}: {refused:?}");
        }
        assert_eq!(vault.with(|s| Ok(s.list().len())).unwrap(), 3);
    }

    #[test]
    fn an_edit_clears_a_site_list_where_the_kind_allows() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        add(
            &vault,
            &json!({"kind": "card", "title": "Visa", "sites": ["shop.example"],
                    "values": {"number": "4242424242424242"}}),
            &mut Map::new(),
        )
        .unwrap();
        add(
            &vault,
            &json!({"kind": "login", "title": "Shop", "sites": ["shop.example"],
                    "other_top_sites": ["pay.example"], "values": {"password": "made-up-6t1v"}}),
            &mut Map::new(),
        )
        .unwrap();
        let mut audit = Map::new();
        let card = edit(
            &vault,
            &json!({"item": "v1", "revision": 1, "sites": []}),
            &mut audit,
        )
        .unwrap();
        assert_eq!(card["item"]["sites"], json!([]));
        assert_eq!(audit["changed"], json!(["sites"]));
        let login = edit(
            &vault,
            &json!({"item": "v2", "revision": 1, "other_top_sites": []}),
            &mut Map::new(),
        )
        .unwrap();
        assert_eq!(login["changed"], json!(["other_top_sites"]));
        assert!(login["item"].get("other_top_sites").is_none());
        assert_eq!(login["item"]["sites"], json!(["shop.example"]));
    }

    #[test]
    fn the_latest_switch_decides_before_any_item_moves() {
        // This host, "pi", is no Mac and holds an off; "mac" is the peer,
        // whose switches say pi is on, older or newer, and maybe mac is off.
        let cases = [
            ("an older on from a stale peer", false, false, false),
            ("a newer on", true, false, true),
            ("a newer on, the peer switched off", true, true, false),
        ];
        for (name, newer, peer_off, admitted) in cases {
            let dir = tempfile::tempdir().unwrap();
            let vault = Vault::new(dir.path().to_path_buf());
            vault.with(|store| store.switch("pi", false)).unwrap();
            let off = vault
                .with(|store| Ok(store.state().hosts[0].modified))
                .unwrap();
            let at = if newer { off + 1 } else { off - 1 };
            let mut hosts = vec![Switch {
                key: "pi".into(),
                on: true,
                modified: at,
            }];
            if peer_off {
                hosts.push(Switch {
                    key: "mac".into(),
                    on: false,
                    modified: at,
                });
            }
            let admit = vault.with(|store| vault.admit(store, "mac", "pi", hosts));
            assert_eq!(admit.is_ok(), admitted, "{name}: {admit:?}");
        }
    }

    #[test]
    fn only_owner_devices_reach_the_vault() {
        assert!(owner_only("device").is_ok());
        for kind in ["agent", "", "Device"] {
            let refused = owner_only(kind).unwrap_err();
            assert_eq!(
                (refused.exit, refused.code.as_str()),
                (Exit::Denied, "owner_only")
            );
            // What an agent may do instead: list, and fill by the page's site.
            assert!(
                refused.message.contains("`latch vault list --host HOST`")
                    && refused
                        .message
                        .contains("run `latch browser fill` without --item"),
                "{refused:?}"
            );
        }
    }

    /// One import of the fixture `export` over a real stream, from the
    /// client's side: the go-ahead, the bytes, the preview (returned too),
    /// then `picks`, or a dropped connection.
    async fn import_over_a_stream(
        vault: &Vault,
        export: &str,
        vaults: &[&str],
        picks: Option<Value>,
    ) -> (Value, Result<Value, Failure>) {
        use iroh::RelayMode;
        let bind = |alpns: Vec<Vec<u8>>| {
            crate::dial::endpoint()
                .relay_mode(RelayMode::Disabled)
                .alpns(alpns)
                .bind()
        };
        let host = bind(vec![wire::ALPN.to_vec()]).await.unwrap();
        let client = bind(vec![]).await.unwrap();
        let accepting = host.accept();
        let (accepted, connection) =
            tokio::join!(async { accepting.await.unwrap().await.unwrap() }, async {
                client.connect(host.addr(), wire::ALPN).await.unwrap()
            });
        let export = fs_export(export);
        let serving = async {
            let (send, mut recv) = accepted.accept_bi().await.unwrap();
            let request: Value =
                serde_json::from_slice(&wire::read_frame(&mut recv).await.unwrap()).unwrap();
            let args = request["args"].clone();
            let (mut send, mut recv) = (send.into(), recv.into());
            let result = import(vault, &args, &mut send, &mut recv, &mut Map::new()).await;
            if let Ok(outcome) = &result {
                let answer = serde_json::to_vec(&Response::Ok(outcome.clone())).unwrap();
                wire::write_frame(&mut send, &answer).await.unwrap();
                send.finish().unwrap();
                if let SendStream::Remote(send) = &mut send {
                    let _ = send.stopped().await;
                }
            }
            result
        };
        let owner = async {
            let (mut send, mut recv) = connection.open_bi().await.unwrap();
            let next = |json: Vec<u8>| serde_json::from_slice::<Value>(&json).unwrap();
            let request = json!({"op": "vault", "args": {"command": "import", "size": export.len(), "vaults": vaults}});
            wire::write_frame(&mut send, &serde_json::to_vec(&request).unwrap())
                .await
                .unwrap();
            assert_eq!(
                next(wire::read_frame(&mut recv).await.unwrap()),
                json!({"ok": {"vaults": vaults}})
            );
            wire::copy(&mut &export[..], &mut send, export.len() as u64)
                .await
                .unwrap();
            let preview = next(wire::read_frame(&mut recv).await.unwrap());
            match &picks {
                Some(picks) => {
                    let picked = serde_json::to_vec(&json!({"picks": picks})).unwrap();
                    wire::write_frame(&mut send, &picked).await.unwrap();
                    send.finish().unwrap();
                    let _ = wire::read_frame(&mut recv).await.unwrap();
                }
                None => connection.close(0u32.into(), b"gone"),
            }
            preview["ok"]["preview"].clone()
        };
        let (result, preview) = tokio::join!(serving, owner);
        client.close().await;
        host.close().await;
        (preview, result)
    }

    fn fs_export(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/tests/fixtures/import/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[tokio::test]
    async fn an_import_is_one_stream_and_a_dropped_owner_saves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());

        let (preview, dropped) = import_over_a_stream(&vault, "chrome.csv", &[], None).await;
        assert_eq!(preview["items"].as_array().unwrap().len(), 2);
        assert_eq!(dropped.unwrap_err().code, "connection_lost");
        assert!(vault.list_if_present().is_empty());

        let (_, outcome) =
            import_over_a_stream(&vault, "chrome.csv", &[], Some(json!([1, 2]))).await;
        assert_eq!(outcome.unwrap()["saved"], 2);
        assert_eq!(vault.list_if_present().len(), 2);
    }

    #[tokio::test]
    async fn a_remote_import_keeps_only_the_vaults_named() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        let (preview, outcome) = import_over_a_stream(
            &vault,
            "onepassword.1pux",
            &["vault-shared"],
            Some(json!([1])),
        )
        .await;
        let titles: Vec<&Value> = preview["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["title"])
            .collect();
        assert_eq!(titles, [&json!("Shared wiki")]);
        assert_eq!(outcome.unwrap()["saved"], 1);
        assert_eq!(vault.list_if_present()[0].title, "Shared wiki");
    }
}

#[cfg(test)]
mod local_tests {
    use super::*;

    #[test]
    fn vault_transactions_reopen_edits_and_keep_both_writers_items() {
        let dir = tempfile::tempdir().unwrap();
        let serving = Vault::new(dir.path().into());
        let local = Vault::new(dir.path().into());
        assert!(serving.with(|s| Ok(s.list())).unwrap().is_empty());
        let args = json!({"kind": "login", "title": "the owner", "sites": ["example.com"], "values": {"username": "the owner", "password": "synthetic-local-value"}});
        add(&local, &args, &mut Map::new()).unwrap();
        assert_eq!(
            serving.with(|s| s.release("v1", "password")).unwrap(),
            "synthetic-local-value"
        );
        add(&serving, &args, &mut Map::new()).unwrap();
        assert_eq!(local.with(|s| Ok(s.list().len())).unwrap(), 2);
    }
}
