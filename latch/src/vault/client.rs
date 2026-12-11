//! `latch vault …`: local owner management, or calls to another host.
//! Phone links always use a running host's receiver.
//!
//! Secrets are typed at a prompt without echo, or read as JSON on stdin,
//! never taken from argv or the environment. An import shows what the
//! export holds, values reduced to whether they are there, and imports only
//! the rows the owner picks, at a prompt or with `--pick`; nothing is
//! picked by default.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::item::{entry_labels, kind_code};
use crate::cli::{VaultArgs, VaultCommand};
use crate::dial::{self, ANSWER_WITHIN};
use crate::failure::{Failure, code};
use crate::hosts;
use crate::state::StateDir;
use crate::term;
use crate::wire::{self, Request};

pub async fn run(state: &StateDir, args: VaultArgs) -> Result<Value, Failure> {
    let asked = args.host.clone();
    let host = if hosts::local_target(state, args.host.as_deref())? {
        None
    } else {
        Some(hosts::resolve(state, args.host).await?)
    };
    let target = Target { state, host };
    let call = |args: Value| Request {
        op: "vault".to_string(),
        args,
        intent: None,
    };
    match args.command {
        // An agent's link cites the owner's message on a host, as its other
        // calls do.
        VaultCommand::List { .. } | VaultCommand::Link { .. } | VaultCommand::Create { .. }
            if target.host.is_none() && args.intent.is_some() =>
        {
            Err(Failure::new(
            code::intent_not_supported,
            "--intent cites the owner's message to a host's gatekeeper; this machine's own vault takes none: omit it".into(),
            ))
        }
        VaultCommand::List {
            site,
            search,
            kind,
            limit,
            all,
        } => {
            let narrow = Narrow::new(site, search, kind, (!all).then_some(limit))?;
            let listed = target
                .call(Request {
                    intent: args.intent,
                    ..call(json!({"command": "list"}))
                })
                .await?;
            narrow.apply(listed)
        }
        VaultCommand::Show { item } => {
            target
                .call(call(json!({"command": "show", "item": item})))
                .await
        }
        VaultCommand::Remove { item, revision } => {
            let request = call(json!({"command": "remove", "item": item, "revision": revision}));
            target.call(request).await
        }
        VaultCommand::Add {
            kind,
            title,
            site,
            other_top_site,
            field,
            ask,
            totp,
            stdin,
        } => {
            let values = match stdin {
                true => with_stdin(&kind, &field)?,
                false => values(&kind, &field, &ask, totp)?,
            };
            let request = call(json!({
                "command": "add",
                "kind": kind,
                "title": title,
                "sites": site,
                "other_top_sites": other_top_site,
                "values": values,
            }));
            target.call(request).await
        }
        VaultCommand::Edit {
            item,
            revision,
            title,
            site,
            no_sites,
            other_top_site,
            no_other_top_sites,
            field,
            ask,
            stdin,
        } => {
            let sites = replaced(site, no_sites);
            let other_top_sites = replaced(other_top_site, no_other_top_sites);
            if title.is_none()
                && sites.is_none()
                && other_top_sites.is_none()
                && field.is_empty()
                && ask.is_empty()
                && !stdin
            {
                return Err(Failure::new(
                    code::bad_arguments,
                    "say what to change: --title, --site, --no-sites, --other-top-site, \
                     --no-other-top-sites, --field, --ask or --stdin"
                        .into(),
                ));
            }
            // The item's kind says which fields it has and which are secret.
            let listed = target.call(call(json!({"command": "list"}))).await?;
            let kind = listed["items"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|meta| meta["item"] == item.as_str())
                .and_then(|meta| meta["kind"].as_str())
                .ok_or_else(|| {
                    Failure::new(code::no_such_item, format!("there is no item {item}"))
                })?
                .to_string();
            let values = match stdin {
                true => with_stdin(&kind, &field)?,
                false => edits(&kind, &field, &ask)?,
            };
            let mut request = json!({
                "command": "edit",
                "item": item,
                "revision": revision,
                "values": values,
            });
            if let Some(title) = title {
                request["title"] = json!(title);
            }
            if let Some(sites) = sites {
                request["sites"] = json!(sites);
            }
            if let Some(tops) = other_top_sites {
                request["other_top_sites"] = json!(tops);
            }
            target.call(call(request)).await
        }
        VaultCommand::Link {
            kind,
            title,
            site,
            field,
            ask,
            page,
        } => {
            // The page sees what the owner types: an agent's link always
            // opens the one its host sets.
            if page.is_some() && state.require_config()?.peer.kind == "agent" {
                return Err(Failure::new(
                    code::bad_arguments,
                    "an agent's link opens the phone page its host sets; omit --page".into(),
                ));
            }
            let values = given(&kind, &field)?;
            let request = Request {
                intent: args.intent,
                ..call(json!({
                    "command": "link",
                    "kind": kind,
                    "title": title,
                    "sites": site,
                    "values": values,
                    "ask": ask,
                }))
            };
            let opened = target.call(request).await?;
            let page = page.as_deref().or(opened["page"].as_str()).unwrap_or_default();
            let url = link_url(page, &opened);
            if term::interactive() {
                eprintln!("{}", term::qr(&url));
                eprintln!("Open on your phone; it works once, for 15 minutes.");
            }
            Ok(json!({"url": url, "link": opened["link"], "expires_in": opened["expires_in"]}))
        }
        VaultCommand::Create {
            kind,
            title,
            site,
            field,
            length,
            no_symbols,
        } => {
            let request = Request {
                intent: args.intent,
                ..call(json!({
                    "command": "create",
                    "kind": kind,
                    "title": title,
                    "sites": site,
                    "values": given(&kind, &field)?,
                    "length": length,
                    "symbols": !no_symbols,
                }))
            };
            target.call(request).await
        }
        VaultCommand::Sync { name, on, yes, .. } => {
            let key = host_key(state, &name).await?;
            if on && !yes {
                confirm_on(&name, asked.as_deref())?;
            }
            let mut answer = target
                .call(call(json!({"command": "switch", "key": key, "on": on})))
                .await?;
            answer["host"] = json!(name);
            Ok(answer)
        }
        VaultCommand::LinkState { link } => {
            let request = call(json!({"command": "link_state", "link": link}));
            target.call(request).await
        }
        VaultCommand::Import {
            file,
            preview,
            pick,
            expect,
            vaults,
        } => {
            // Rows are picked at a prompt only by a person who can see it.
            if !preview && pick.is_none() && !term::interactive() {
                let mut failure = Failure::new(
                    code::no_terminal,
                    "the rows to import are picked at a prompt, and there is no terminal".into(),
                );
                failure.next = Some(
                    format!(
                        "latch vault import {} --preview, then --pick ROWS",
                        file.display()
                    )
                    .into(),
                );
                return Err(failure);
            }
            let Some(host) = &target.host else {
                return match preview {
                    true => super::local::preview(state, &file, &vaults),
                    false => super::local::import(
                        state,
                        &file,
                        pick.as_deref(),
                        expect.as_deref(),
                        &vaults,
                    ),
                };
            };
            let link = dial::connect(state, host).await?;
            let result = import(
                &link.connection,
                &file,
                preview,
                pick.as_deref(),
                expect.as_deref(),
                &vaults,
            )
            .await;
            link.close();
            result.map_err(dial::naming(host))
        }
    }
}

/// The peer key of the owner's host `name`, as `latch status` lists it.
async fn host_key(state: &StateDir, name: &str) -> Result<String, Failure> {
    let config = state.require_login()?;
    let peers = crate::plow::Plow::from_state(state)?.list_peers().await?;
    let hosts = hosts::only_hosts(peers, &config.peer.key);
    Ok(hosts::pick(Some(name), &hosts)?.key)
}

/// Turning sync on puts the owner's secrets on that host: a person at a
/// terminal says yes, and a program passes `--yes`, against the same vault
/// (`--host`).
fn confirm_on(name: &str, vault_host: Option<&str>) -> Result<(), Failure> {
    let warning = format!(
        "This copies your whole vault, secrets included, to {name}, which keeps them; turning it off later stops changes, and does not remove them."
    );
    if !term::interactive() {
        let mut failure = Failure::new(code::confirmation_required, warning);
        let host = vault_host.map_or(String::new(), |host| {
            format!("--host {} ", crate::login::shell_quoted(host))
        });
        let name = crate::login::shell_quoted(name);
        failure.next = Some(format!("latch vault {host}sync {name} --on --yes").into());
        return Err(failure);
    }
    eprintln!("{warning}");
    if !term::confirm(&format!("Turn on vault sync for {name}?")) {
        let message = format!("vault sync for {name:?} is unchanged");
        return Err(Failure::new(code::confirmation_required, message));
    }
    Ok(())
}

/// What `vault list` keeps of the host's list: the items that match every
/// filter given, at most `limit` of them, with how many matched and, when
/// some are left out, how to find them. The host sends the whole list, so
/// this reads an owner's list and an agent's alike, from any host.
struct Narrow {
    site: Option<String>,
    search: Option<String>,
    kind: Option<String>,
    limit: Option<usize>,
}

impl Narrow {
    fn new(
        site: Option<String>,
        search: Option<String>,
        kind: Option<String>,
        limit: Option<usize>,
    ) -> Result<Narrow, Failure> {
        let usage = |message: String| Failure::new(code::usage, message);
        let site = site
            .map(|site| super::sites::registrable(&site).map_err(usage))
            .transpose()?;
        if let Some(kind) = &kind
            && kind_code(kind).is_none()
        {
            return Err(usage(format!(
                "--kind is login, card, identity or note, not {kind:?}"
            )));
        }
        Ok(Narrow {
            site,
            search: search.map(|text| text.to_lowercase()),
            kind,
            limit,
        })
    }

    fn keeps(&self, item: &Value) -> bool {
        let sites: Vec<&str> = item["sites"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let site = self.site.as_ref().is_none_or(|wanted| {
            sites
                .iter()
                .any(|site| super::sites::registrable(site).as_ref() == Ok(wanted))
        });
        let search = self.search.as_ref().is_none_or(|text| {
            let title = item["title"].as_str().unwrap_or_default().to_lowercase();
            title.contains(text) || sites.iter().any(|site| site.to_lowercase().contains(text))
        });
        let kind = self
            .kind
            .as_ref()
            .is_none_or(|kind| item["kind"].as_str() == Some(kind));
        site && search && kind
    }

    fn apply(&self, mut listed: Value) -> Result<Value, Failure> {
        let items = listed["items"].as_array().cloned().unwrap_or_default();
        // A host that predates kinds in an agent's list would match none.
        if self.kind.is_some() && items.iter().any(|item| item["kind"].is_null()) {
            let mut outdated = Failure::new(
                code::host_outdated,
                "that host's latch doesn't say each item's kind, so --kind can't narrow its list"
                    .into(),
            );
            outdated.next = Some(
                "ask the owner to update latch on that host, or narrow with --site or --search"
                    .into(),
            );
            return Err(outdated);
        }
        let matched: Vec<Value> = items.into_iter().filter(|item| self.keeps(item)).collect();
        let total = matched.len();
        let shown: Vec<Value> = matched
            .into_iter()
            .take(self.limit.unwrap_or(usize::MAX))
            .collect();
        let more = total - shown.len();
        listed["items"] = json!(shown);
        listed["total"] = json!(total);
        if more > 0 {
            listed["more"] = json!(format!(
                "{more} more; narrow with --site SITE, --search TEXT or --kind KIND, or show them with --all"
            ));
        }
        Ok(listed)
    }
}

struct Target<'a> {
    state: &'a StateDir,
    host: Option<crate::plow::Peer>,
}

impl Target<'_> {
    async fn call(&self, request: Request) -> Result<Value, Failure> {
        if let Some(host) = &self.host {
            return dial::call(self.state, host, &request, ANSWER_WITHIN).await;
        }
        // Open links live in the running host's memory.
        if ["link", "link_state"].contains(&request.args["command"].as_str().unwrap_or_default()) {
            super::local::link(self.state, request.args).await
        } else {
            super::local::call(self.state, request.args)
        }
    }
}

/// An edit's new site list: the sites given, or none when cleared; `None`
/// leaves the item's list as it is.
fn replaced(given: Vec<String>, clear: bool) -> Option<Vec<String>> {
    (clear || !given.is_empty()).then_some(given)
}

/// A new item's values: ordinary ones from `--field`, secret ones typed at
/// a prompt without echo. A secret on the command line is refused.
fn values(
    kind: &str,
    fields: &[String],
    ask: &[String],
    totp: bool,
) -> Result<Map<String, Value>, Failure> {
    let mut values = given(kind, fields)?;
    // What every kind is asked for, and what the owner adds with --ask.
    let mut asked: Vec<String> = match kind {
        "login" => vec!["password".into()],
        "card" => vec!["number".into(), "code".into()],
        _ => Vec::new(),
    };
    if totp {
        asked.push("totp".into());
    }
    asked.extend(ask.iter().cloned());
    values.extend(prompted(kind, &asked, false)?);
    Ok(values)
}

/// An edit's changed values: `--field` ones (empty clears), and the
/// `--ask` ones typed at a prompt, where typing nothing is refused.
fn edits(kind: &str, fields: &[String], ask: &[String]) -> Result<Map<String, Value>, Failure> {
    let mut values = given(kind, fields)?;
    values.extend(prompted(kind, ask, true)?);
    Ok(values)
}

/// The labels a `kind` has, and whether each is secret.
fn labels(kind: &str) -> Result<Vec<(&'static str, bool)>, Failure> {
    let code = kind_code(kind).ok_or_else(|| {
        Failure::new(
            code::bad_item,
            "--kind is login, card, identity or note".into(),
        )
    })?;
    Ok(entry_labels(code))
}

fn known(labels: &[(&'static str, bool)], kind: &str, label: &str) -> Option<(&'static str, bool)> {
    labels
        .iter()
        .find(|(l, _)| *l == label || (kind == "card" && label == "cvv" && *l == "code"))
        .copied()
}

/// `--field LABEL=VALUE` values; a secret label is refused, its value unread.
fn given(kind: &str, fields: &[String]) -> Result<Map<String, Value>, Failure> {
    let labels = labels(kind)?;
    let mut values = Map::new();
    for pair in fields {
        let (label, value) = pair.split_once('=').ok_or_else(|| {
            Failure::new(
                code::bad_arguments,
                format!("--field takes LABEL=VALUE, not {pair:?}"),
            )
        })?;
        let Some((_, secret)) = known(&labels, kind, label) else {
            return Err(Failure::new(
                code::bad_item,
                format!("a {kind} has no field {label:?}"),
            ));
        };
        if secret {
            let message = format!("{label} is secret: never given on the command line");
            let mut failure = Failure::new(code::secret_in_argv, message);
            failure.next =
                Some(format!("pipe it as JSON with --stdin: {{{label:?}: \"…\"}}").into());
            return Err(failure);
        }
        values.insert(label.to_string(), json!(value));
    }
    Ok(values)
}

/// `--field` values and `--stdin` ones, which are never prompted for.
fn with_stdin(kind: &str, fields: &[String]) -> Result<Map<String, Value>, Failure> {
    let mut values = given(kind, fields)?;
    // A pipe left open is cut off, as for every --stdin.
    let bytes = crate::input::read_all(Duration::from_secs(30), MAX_STDIN_VALUES)?;
    if bytes.len() > MAX_STDIN_VALUES {
        let message = "stdin is over 1 MiB; nothing was saved";
        return Err(Failure::new(code::stdin_too_big, message.into()));
    }
    let read = read_values(&bytes, kind)?;
    for (label, value) in read {
        if values.contains_key(&label) {
            return Err(Failure::new(
                code::bad_arguments,
                format!("{label} is given twice: in --field and on stdin"),
            ));
        }
        values.insert(label, value);
    }
    Ok(values)
}

/// The most `--stdin` reads: far more than any item's values.
const MAX_STDIN_VALUES: usize = 1 << 20;

/// `--stdin`'s values: one JSON object of strings by the kind's labels. An
/// error never repeats what was read.
fn read_values(input: &[u8], kind: &str) -> Result<Map<String, Value>, Failure> {
    let bad = || {
        let message = "--stdin takes one JSON object of field values by label, each a string, \
                       e.g. {\"password\": \"…\"}";
        Failure::new(code::bad_values, message.into())
    };
    let values: Map<String, Value> = serde_json::from_slice(input).map_err(|_| bad())?;
    let labels = labels(kind)?;
    for (label, value) in &values {
        if !value.is_string() {
            return Err(bad());
        }
        if known(&labels, kind, label).is_none() {
            return Err(Failure::new(
                code::bad_item,
                format!("a {kind} has no field {label:?}"),
            ));
        }
    }
    Ok(values)
}

/// Values typed at a prompt without echo, one per label. With `required`,
/// typing nothing is refused rather than read as "leave it out".
fn prompted(kind: &str, asked: &[String], required: bool) -> Result<Map<String, Value>, Failure> {
    let labels = labels(kind)?;
    for label in asked {
        if known(&labels, kind, label).is_none() {
            return Err(Failure::new(
                code::bad_item,
                format!("a {kind} has no field {label:?}"),
            ));
        }
    }
    let mut values = Map::new();
    // Never a prompt nobody sees: without a terminal, the secrets come
    // with --stdin or not at all.
    if !term::interactive() && !asked.is_empty() {
        let message = format!(
            "{} asked for at a prompt, and there is no terminal",
            asked.join(", ")
        );
        let example: Vec<String> = asked
            .iter()
            .map(|label| format!("{label:?}: \"…\""))
            .collect();
        let mut failure = Failure::new(code::no_terminal, message);
        failure.next =
            Some(format!("pipe them as JSON with --stdin: {{{}}}", example.join(", ")).into());
        return Err(failure);
    }
    for label in asked {
        let prompt = if label == "totp" {
            "authenticator key (or otpauth:// link)"
        } else {
            label.as_str()
        };
        let value = term::ask_secret(&format!("{prompt}: "));
        if value.is_empty() {
            if required {
                return Err(Failure::new(
                    code::nothing_typed,
                    format!("nothing was typed for {label}; leave out --ask {label} to keep it"),
                ));
            }
            continue;
        }
        values.insert(label.clone(), json!(value));
    }
    Ok(values)
}

/// The phone link: the page's address, then after `#`, which a browser
/// never sends to the page's server, the host's key, its relay and an
/// owner's link's code, or for an agent's link the request's id and the
/// Plow the page signs the owner in to, when it is not Plow's own.
fn link_url(page: &str, opened: &Value) -> String {
    let page = page.split('#').next().unwrap_or_default();
    let part = |key: &str| {
        let value = opened[key].as_str().unwrap_or_default();
        url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
    };
    let mut url = format!("{page}#h={}&r={}", part("host"), part("relay"));
    if opened["code"].is_string() {
        url += &format!("&c={}", part("code"));
    } else {
        url += &format!("&l={}", part("link"));
        if opened["plow"] != "https://api.plow.co" {
            url += &format!("&p={}", part("plow"));
        }
    }
    url
}

/// Sends the export and gets the preview; with `preview` that is the
/// answer, and the host keeps nothing. Otherwise picks rows (`pick`, or at
/// a prompt) and commits only those; with `expect`, only if the host finds
/// the rows unchanged since the preview that gave it. With `vaults`, the
/// host previews and imports only those 1Password vaults' rows.
async fn import(
    connection: &crate::transport::Connection,
    path: &Path,
    preview: bool,
    pick: Option<&str>,
    expect: Option<&str>,
    vaults: &[String],
) -> Result<Value, Failure> {
    let export = super::import::read(path)?;
    let size = export.len() as u64;
    let mut args = json!({"command": if preview { "preview" } else { "import" }, "size": size});
    if !vaults.is_empty() {
        args["vaults"] = json!(vaults);
    }
    let request = Request {
        op: "vault".to_string(),
        args,
        intent: None,
    };
    // One stream: the go-ahead, the bytes, the preview, the picks, the
    // outcome. The host drops the export if the stream ends before picks.
    let (mut send, mut recv) = dial::start(connection, &request).await?;
    dial::answer(connection, &mut recv, ANSWER_WITHIN).await?;
    wire::copy(&mut export.as_slice(), &mut send, size)
        .await
        .map_err(|_| dial::lost(connection, true))?;
    if preview {
        send.finish().map_err(|_| dial::lost(connection, true))?;
        let previewed = dial::answer(connection, &mut recv, ANSWER_WITHIN).await?;
        only_vaults(&previewed["preview"], vaults)?;
        return Ok(previewed);
    }
    let previewed = dial::answer(connection, &mut recv, ANSWER_WITHIN).await?;
    let preview = &previewed["preview"];
    only_vaults(preview, vaults)?;
    let picks = choose(preview, pick)?;
    if expect.is_some() && preview["expect"].is_null() {
        // A host that predates `expect` would import unchecked.
        let mut outdated = Failure::new(
            code::host_outdated,
            "that host's latch can't check --expect".into(),
        );
        outdated.next = Some("update latch on that host, or import without --expect".into());
        return Err(outdated);
    }
    let picked =
        serde_json::to_vec(&json!({"picks": picks, "expect": expect})).expect("serializes");
    wire::write_frame(&mut send, &picked)
        .await
        .map_err(|_| dial::lost(connection, true))?;
    send.finish().map_err(|_| dial::lost(connection, true))?;
    let mut outcome = dial::answer(connection, &mut recv, ANSWER_WITHIN).await?;
    outcome["source"] = preview["source"].clone();
    outcome["picked"] = json!(picks);
    Ok(outcome)
}

/// A host that predates `--vault` previews every vault: refused before a
/// row of a vault left out can be picked.
fn only_vaults(preview: &Value, vaults: &[String]) -> Result<(), Failure> {
    let mut shown = preview["vaults"].as_array().into_iter().flatten();
    if vaults.is_empty() || shown.all(|v| vaults.iter().any(|id| v["id"] == **id)) {
        return Ok(());
    }
    let mut outdated = Failure::new(
        code::host_outdated,
        "that host's latch can't import only some vaults".into(),
    );
    outdated.next = Some("update latch on that host, or import without --vault".into());
    Err(outdated)
}

/// The rows `given` names (`--pick`), or those picked at a prompt.
pub(super) fn choose(preview: &Value, given: Option<&str>) -> Result<Vec<usize>, Failure> {
    let rows = preview["items"].as_array().map_or(0, Vec::len);
    if let Some(given) = given {
        return pick(given, rows);
    }
    show(preview);
    if rows == 0 {
        return Ok(Vec::new());
    }
    pick(
        &term::ask("Import which? Numbers or ranges (1,3-5), \"all\", or nothing to import none: "),
        rows,
    )
}

/// The preview, for the owner, on stderr: stdout stays the command's JSON.
fn show(preview: &Value) {
    eprintln!("{} export:", preview["source"].as_str().unwrap_or("this"));
    for row in preview["items"].as_array().into_iter().flatten() {
        let mut facts = Vec::new();
        if row["has_password"] == true {
            facts.push("password");
        }
        if row["has_totp"] == true {
            facts.push("authenticator key");
        }
        let state = if row["duplicate"] == true {
            " (already in the vault)".to_string()
        } else if row["changed"].as_array().is_some_and(|c| !c.is_empty()) {
            format!(" (updates the vault's {})", row["changed"])
        } else {
            String::new()
        };
        let vault = row["vault"]["name"]
            .as_str()
            .map(|v| format!(" [{v}]"))
            .unwrap_or_default();
        eprintln!(
            "  {:>3}. {} {}{} {} {}{}{}",
            row["pick"],
            row["kind"].as_str().unwrap_or(""),
            term::one_line(row["title"].as_str().unwrap_or("")),
            vault,
            term::one_line(row["username"].as_str().unwrap_or("")),
            term::one_line(row["url"].as_str().unwrap_or("")),
            if facts.is_empty() {
                String::new()
            } else {
                format!(" ({})", facts.join(", "))
            },
            state
        );
        for warning in row["warnings"].as_array().into_iter().flatten() {
            eprintln!("       {}", warning.as_str().unwrap_or(""));
        }
    }
    for skipped in preview["skipped"].as_array().into_iter().flatten() {
        eprintln!(
            "  set aside: {}: {}",
            term::one_line(skipped["title"].as_str().unwrap_or("")),
            skipped["reason"].as_str().unwrap_or("")
        );
    }
}

/// `1,3-5`, `all`, or nothing (none).
pub fn pick(answer: &str, rows: usize) -> Result<Vec<usize>, Failure> {
    let answer = answer.trim();
    if answer.is_empty() {
        return Ok(Vec::new());
    }
    if answer.eq_ignore_ascii_case("all") {
        return Ok((1..=rows).collect());
    }
    let bad = || {
        Failure::new(
            code::bad_pick,
            format!("{answer:?} is not a pick of rows 1-{rows}"),
        )
    };
    let mut picks = Vec::new();
    for part in answer.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (from, to) = match part.split_once('-') {
            Some((a, b)) => (
                a.trim().parse::<usize>().map_err(|_| bad())?,
                b.trim().parse::<usize>().map_err(|_| bad())?,
            ),
            None => {
                let n = part.parse::<usize>().map_err(|_| bad())?;
                (n, n)
            }
        };
        if from == 0 || to > rows || from > to {
            return Err(bad());
        }
        for n in from..=to {
            if !picks.contains(&n) {
                picks.push(n);
            }
        }
    }
    Ok(picks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_sync_on_without_a_terminal_suggests_a_retry_against_the_same_vault() {
        for (vault, retry) in [
            (Some("mac"), "latch vault --host mac sync pi --on --yes"),
            (None, "latch vault sync pi --on --yes"),
        ] {
            let failure = confirm_on("pi", vault).unwrap_err();
            assert_eq!(failure.code, code::confirmation_required.name);
            assert_eq!(failure.next.as_deref(), Some(retry));
        }
    }

    #[test]
    fn the_picker_takes_numbers_ranges_all_or_nothing() {
        assert_eq!(pick("", 4).unwrap(), Vec::<usize>::new());
        assert_eq!(pick("all", 3).unwrap(), [1, 2, 3]);
        assert_eq!(pick("1, 3-4,3", 4).unwrap(), [1, 3, 4]);
        assert!(pick("0", 4).is_err());
        assert!(pick("5", 4).is_err());
        assert!(pick("2-1", 4).is_err());
        assert!(pick("x", 4).is_err());
    }

    #[test]
    fn a_host_that_previews_a_vault_left_out_is_refused_as_outdated() {
        let preview = json!({"vaults": [{"id": "personal"}, {"id": "work"}]});
        let kept = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            only_vaults(&preview, &ids)
        };
        assert!(kept(&[]).is_ok());
        assert!(kept(&["personal", "work"]).is_ok());
        assert_eq!(kept(&["personal"]).unwrap_err().code, "host_outdated");
    }

    #[test]
    fn the_link_carries_everything_after_the_hash() {
        let opened = json!({"host": "ab12", "relay": "https://relay.example/", "code": "c0de"});
        assert_eq!(
            link_url("http://localhost:8731/#old", &opened),
            "http://localhost:8731/#h=ab12&r=https%3A%2F%2Frelay.example%2F&c=c0de"
        );
    }

    #[test]
    fn secrets_are_never_taken_from_argv() {
        let refused = values("login", &["password=hunter2".into()], &[], false)
            .err()
            .unwrap();
        assert_eq!(refused.code, "secret_in_argv");
        assert!(!refused.message.contains("hunter2"));
        assert_eq!(
            refused.next.as_deref(),
            Some(r#"pipe it as JSON with --stdin: {"password": "…"}"#)
        );
        let refused = values("card", &["cvv=737".into()], &[], false)
            .err()
            .unwrap();
        assert_eq!(refused.code, "secret_in_argv");
        assert_eq!(
            values("identity", &["shoe=9".into()], &[], false)
                .err()
                .unwrap()
                .code,
            "bad_item"
        );
    }

    #[test]
    fn stdin_values_are_strings_by_the_kinds_labels_and_never_echoed() {
        let read = |text: &str, kind: &str| read_values(text.as_bytes(), kind);
        let values = read(r#"{"password": "made-up-9f3k", "totp": ""}"#, "login").unwrap();
        assert_eq!(values["password"], "made-up-9f3k");
        assert_eq!(values["totp"], "");
        assert_eq!(read(r#"{"cvv": "737"}"#, "card").unwrap()["cvv"], "737");
        for (text, code) in [
            (r#"{"password": 41551}"#, "bad_values"),
            (r#"["made-up-9f3k"]"#, "bad_values"),
            (r#"{"password": "made-up-9f3k""#, "bad_values"),
            (r#"{"pin": "made-up-9f3k"}"#, "bad_item"),
        ] {
            let refused = read(text, "login").unwrap_err();
            assert_eq!(refused.code, code, "{text}");
            assert!(!refused.message.contains("made-up-9f3k"), "{text}");
            assert!(!refused.message.contains("41551"), "{text}");
        }
    }

    #[test]
    fn a_site_list_is_kept_replaced_or_cleared() {
        assert_eq!(replaced(vec![], false), None);
        assert_eq!(
            replaced(vec!["shop.example".into()], false),
            Some(vec!["shop.example".to_string()])
        );
        assert_eq!(replaced(vec![], true), Some(vec![]));
    }

    #[test]
    fn an_edit_takes_no_secret_from_argv_and_clears_with_an_empty_value() {
        for (kind, field) in [
            ("login", "password=made-up-9f3k"),
            ("login", "totp=JBSWY3DPEHPK3PXP"),
            ("card", "number=4242424242424242"),
            ("identity", "ssn=078-05-1120"),
        ] {
            let refused = edits(kind, &[field.into()], &[]).err().unwrap();
            assert_eq!(refused.code, "secret_in_argv", "{field}");
            let value = field.split_once('=').unwrap().1;
            assert!(!refused.message.contains(value));
        }
        let cleared = edits("login", &["username=".into()], &[]).unwrap();
        assert_eq!(cleared["username"], "");
        // A field the kind lacks is refused before anything is asked.
        assert_eq!(
            edits("login", &[], &["code".into()]).err().unwrap().code,
            "bad_item"
        );
    }

    /// 2,000 items as a host lists them, as many as an owner imports from
    /// a password manager.
    fn two_thousand() -> Value {
        let mut items: Vec<Value> = (0..1998)
            .map(|i| json!({"item": format!("v{}", i + 1), "kind": "login", "title": format!("Shop {i:04}"), "sites": [format!("shop{i:04}.com")]}))
            .collect();
        items.push(json!({"item": "v1999", "kind": "login", "title": "Crate & Barrel", "sites": ["crateandbarrel.com"]}));
        items.push(json!({"item": "v2000", "kind": "card", "title": "Plow card", "sites": []}));
        json!({"items": items, "next": "how to use one"})
    }

    fn narrow(
        site: Option<&str>,
        search: Option<&str>,
        kind: Option<&str>,
        limit: Option<usize>,
    ) -> Value {
        let own = |s: Option<&str>| s.map(str::to_string);
        Narrow::new(own(site), own(search), own(kind), limit)
            .unwrap()
            .apply(two_thousand())
            .unwrap()
    }

    fn ids(listed: &Value) -> Vec<&str> {
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["item"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn two_thousand_items_list_a_page_and_narrow_to_what_is_asked() {
        let first = narrow(None, None, None, Some(50));
        assert_eq!(ids(&first).len(), 50);
        assert_eq!(first["total"], 2000);
        assert_eq!(first["next"], "how to use one");
        assert!(first["more"].as_str().unwrap().starts_with("1950 more;"));
        let all = narrow(None, None, None, None);
        assert_eq!((ids(&all).len(), all.get("more")), (2000, None));

        let at = |site| ids(&narrow(Some(site), None, None, Some(50))).join(",");
        assert_eq!(at("https://www.crateandbarrel.com/cart"), "v1999");
        assert_eq!(at("shop0420.com"), "v421");
        assert_eq!(at("crate.example"), "");
        assert_eq!(
            ids(&narrow(None, Some("BARREL"), None, Some(50))),
            ["v1999"]
        );
        assert_eq!(ids(&narrow(None, None, Some("card"), Some(50))), ["v2000"]);
        let both = narrow(None, Some("shop 19"), Some("login"), Some(3));
        assert_eq!(ids(&both), ["v1901", "v1902", "v1903"]);
        assert_eq!(both["total"], 98);
    }

    /// An older host's list for an agent has no kinds: --kind says the
    /// host needs updating rather than reporting an empty vault.
    #[test]
    fn kind_against_a_host_that_lists_no_kinds_says_to_update_it() {
        let older = json!({"items": [
            {"item": "v1", "title": "Plow card", "sites": []},
            {"item": "v2", "title": "Shop", "sites": ["shop.example"]},
        ], "next": "how to sign in"});
        let kind = |listed: Value| {
            Narrow::new(None, None, Some("card".into()), Some(50))
                .unwrap()
                .apply(listed)
        };
        let refused = kind(older.clone()).err().unwrap();
        assert_eq!(refused.code, "host_outdated");
        assert!(refused.next.unwrap().contains("update latch on that host"));
        // The other filters still read it.
        let site = Narrow::new(Some("shop.example".into()), None, None, Some(50)).unwrap();
        assert_eq!(site.apply(older).unwrap()["total"], 1);
        // An empty list has nothing to tell kinds by, and is empty.
        assert_eq!(kind(json!({"items": []})).unwrap()["total"], 0);
    }

    #[test]
    fn a_kind_or_site_it_cannot_read_is_a_usage_error() {
        let wallet = Narrow::new(None, None, Some("wallet".into()), None)
            .err()
            .unwrap();
        assert_eq!(wallet.code, "usage");
        let site = Narrow::new(Some("not a site".into()), None, None, None)
            .err()
            .unwrap();
        assert_eq!(site.code, "usage");
    }
}
