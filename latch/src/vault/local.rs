//! Owner management on this state folder; only phone links need a live serve.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::{client, host, import};
use crate::audit::{self, AuditLog};
use crate::failure::Failure;
use crate::state::StateDir;

fn audited(
    state: &StateDir,
    command: &str,
    action: impl FnOnce(&host::Vault, &mut Map<String, Value>) -> Result<Value, Failure>,
) -> Result<Value, Failure> {
    let config = state.require_login()?;
    // Refuse a broken or unwritable audit before changing the vault.
    let mut log = AuditLog::open(state.path.join(audit::FILE))?;
    let vault = host::Vault::new(state.path.clone());
    let mut args = Map::new();
    args.insert("command".into(), json!(command));
    let outcome = host::owner_only(&config.peer.kind).and_then(|()| action(&vault, &mut args));
    let done = host::done(outcome, args);
    let mut record = audit::record(
        &config.peer.key,
        None,
        "vault",
        crate::serve::decision(&done.response),
        &done.outcome,
    );
    record.caller_name = Some(config.peer.name.clone());
    record.args = done.audit_args;
    let id = log.append(record)?;
    crate::serve::with_audit_id(done.response, id).into_result()
}

pub(super) fn call(state: &StateDir, args: Value) -> Result<Value, Failure> {
    let command = args["command"].as_str().unwrap_or_default();
    audited(state, command, |vault, audit| {
        host::manage(vault, &args, audit)
    })
}

/// A saved login's password, for the Mac app's window alone (`gui.rs`),
/// which asks macOS to check the owner first. No command or operation leads
/// here, and the value goes in no answer, error or record.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn password(state: &StateDir, id: &str) -> Result<String, Failure> {
    use super::{classify, item, store::Backend};
    let mut password = String::new();
    audited(state, "reveal", |vault, audit| {
        audit.insert("item".into(), json!(id));
        password = vault
            .with(|store| Ok(store.item(id)))?
            .filter(|item| item.raw.kind == item::LOGIN)
            .and_then(|item| classify::slot(&item.raw, classify::PASSWORD))
            .ok_or_else(|| {
                let code = crate::failure::code::no_such_item;
                Failure::new(code, "no such login has a password".into())
            })?;
        Ok(json!({}))
    })?;
    Ok(password)
}

/// An export in `path`, parsed, kept to the 1Password `vaults` named (all
/// if none) and marked against the vault.
fn read_export(
    vault: &host::Vault,
    path: &Path,
    vaults: &[String],
) -> Result<import::Parsed, Failure> {
    let mut parsed = import::parse(&import::read(path)?)?;
    import::keep_vaults(&mut parsed, vaults)?;
    vault.with(|store| import::mark_against(store, &mut parsed))?;
    Ok(parsed)
}

/// What an export holds, as an import would show it. It changes nothing,
/// so, like a rules preview, it is not audited.
pub(super) fn preview(state: &StateDir, path: &Path, vaults: &[String]) -> Result<Value, Failure> {
    let config = state.require_login()?;
    host::owner_only(&config.peer.kind)?;
    let parsed = read_export(&host::Vault::new(state.path.clone()), path, vaults)?;
    Ok(json!({"preview": import::preview(&parsed)}))
}

/// Imports the rows `pick` names, or those picked at a prompt; with
/// `expect`, only if they still mean what that preview showed.
pub(super) fn import(
    state: &StateDir,
    path: &Path,
    pick: Option<&str>,
    expect: Option<&str>,
    vaults: &[String],
) -> Result<Value, Failure> {
    audited(state, "import", |vault, audit| {
        let mut parsed = read_export(vault, path, vaults)?;
        audit.insert("source".into(), json!(parsed.source));
        audit.insert("rows".into(), json!(parsed.items.len()));
        let preview = import::preview(&parsed);
        let picks = client::choose(&preview, pick)?;
        // No lock is held while the owner chooses. Commit checks current revisions.
        let outcome = vault.with(|store| match expect {
            Some(expect) => import::commit_expecting(store, &mut parsed, &picks, expect),
            None => Ok(import::commit(store, &parsed, &picks)),
        })?;
        audit.insert("picked".into(), json!(picks.len()));
        audit.insert("result".into(), json!({"saved": outcome.saved, "updated": outcome.updated, "duplicates": outcome.duplicates, "failed": outcome.failed.len()}));
        let mut result = json!(outcome);
        result["source"] = preview["source"].clone();
        result["picked"] = json!(picks);
        Ok(result)
    })
}

pub(super) async fn link(state: &StateDir, args: Value) -> Result<Value, Failure> {
    let mut peer = state.require_config()?.peer;
    host::owner_only(&peer.kind)?;
    peer.this_machine = true;
    crate::dial::call(
        state,
        &peer,
        &crate::wire::Request {
            op: "vault".into(),
            args,
            intent: None,
        },
        crate::dial::ANSWER_WITHIN,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_logins_password_is_read_and_the_audit_names_the_item_alone() {
        let (_dir, state) = crate::state::logged_in_device();
        let vault = host::Vault::new(state.path.clone());
        for item in [
            json!({"kind": "login", "title": "Shop", "sites": ["shop.example"],
                   "values": {"password": "made-up-4j2x"}}),
            json!({"kind": "card", "title": "Visa", "values": {"number": "4111111111111111"}}),
        ] {
            host::add(&vault, &item, &mut Map::new()).unwrap();
        }
        // An imported login with no password, but a field of its own by that name.
        let raw = json!({"type": 1, "name": "Bank", "fields": [
            {"name": "password", "value": "made-up-field", "type": 1}]});
        let imported = json!({"id": "", "revision": 0, "sites": ["bank.example"],
                              "other_top_sites": [], "raw": raw});
        let imported = serde_json::from_value(imported).unwrap();
        vault
            .with(|store| crate::vault::store::Backend::add(store, imported))
            .unwrap();
        assert_eq!(password(&state, "v1").unwrap(), "made-up-4j2x");
        for item in ["v2", "v3"] {
            assert_eq!(password(&state, item).unwrap_err().code, "no_such_item");
        }
        let records = audit::read_all(&state.path.join(audit::FILE)).unwrap();
        assert_eq!(records[0].args, json!({"command": "reveal", "item": "v1"}));
        let said = crate::dashboard::recorded_command(&records[0]);
        assert_eq!(said.unwrap(), "Password shown in the Mac app");
        assert!(!serde_json::to_string(&records).unwrap().contains("made-up"));
    }
}
