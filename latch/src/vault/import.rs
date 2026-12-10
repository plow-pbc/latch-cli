//! Imports: the exports other password managers write, read into vault
//! items, ported from the Latch app with its rules and tests.
//!
//! Formats: the CSVs Apple Passwords, 1Password, Chrome and Bitwarden
//! write (and any CSV with Title, URL, Username and Password columns),
//! 1Password's "Copy item JSON", 1Password's 1PUX export, and Bitwarden's
//! JSON export. Logins first; Bitwarden's exports also carry cards,
//! identities and notes, and a 1PUX credit cards, which come along; every
//! other kind is set aside with its reason, never squeezed into a login.
//!
//! The owner picks what to import from a preview; nothing is picked by
//! default. A rule that holds everywhere here: no preview, warning, skip
//! reason or error ever contains a field's value.

use std::fs::File;
use std::io::{Cursor, Read, Seek, Write};
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::item::{CARD, IDENTITY, Item, LOGIN, Login, NOTE, Raw, Uri, kind_name};
use super::sites;
use super::store::Backend;
use super::totp::Params;
use crate::failure::{Failure, code};

/// Larger than any real export; a cap, not a target.
pub const MAX_IMPORT_BYTES: usize = 20 * 1024 * 1024;
/// The most a 1PUX's `export.data` may inflate to.
const MAX_INFLATED_BYTES: u64 = 64 * 1024 * 1024;
const NOT_1PUX: &str = "this doesn't look like a 1PUX export. In 1Password choose File > Export, pick your account, and choose the 1PUX format";

/// The 1Password vault a row came from (1PUX only).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Source {
    pub id: String,
    pub name: String,
}

/// One item as the export described it, ready to save.
#[derive(Clone, Debug)]
pub struct Imported {
    pub item: Item,
    /// The first site's address as written, for the preview.
    pub url: String,
    pub warnings: Vec<String>,
    pub vault: Option<Source>,
    /// The vault already holds this item with the same secrets.
    pub duplicate: bool,
    /// The vault holds this login with a changed password or key: saving it
    /// edits that item, only these fields, at the revision read here.
    pub update: Option<Update>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub item: String,
    pub revision: u64,
    pub password: bool,
    pub totp: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Skipped {
    pub title: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault: Option<Source>,
    /// One heading for rows set aside for the same cause, where each
    /// reason names its own row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<&'static str>,
}

pub struct Parsed {
    pub source: String,
    pub items: Vec<Imported>,
    pub skipped: Vec<Skipped>,
}

fn usage(message: &str) -> Failure {
    Failure::new(code::bad_import, message.to_string())
}

/// Reads an export: a zip is a 1PUX, text opening with `{` is JSON
/// (Bitwarden's export or 1Password's item), anything else is CSV.
pub fn parse(bytes: &[u8]) -> Result<Parsed, Failure> {
    if bytes.starts_with(b"PK\x03\x04") {
        return parse_1pux(bytes);
    }
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(usage("that is too large to be a passwords export"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| usage("that export is not text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lead = text.trim_start();
    if lead.is_empty() {
        return Err(usage("there is nothing to read"));
    }
    if lead.starts_with('{') {
        let value: Value = serde_json::from_str(lead).map_err(|_| {
            usage("that is not readable as JSON. From 1Password, right-click the item, choose \"Copy item JSON\", and paste all of it; from Bitwarden, export the vault as unencrypted JSON")
        })?;
        if value.get("items").is_some() {
            return parse_bitwarden_json(&value);
        }
        return parse_onepassword_item(&value);
    }
    parse_csv(text)
}

/// RFC 4180 rows, as both Apple and 1Password write them; blank lines are
/// not empty logins.
pub fn csv_rows(text: &str) -> Result<Vec<Vec<String>>, Failure> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|_| usage("that CSV could not be read"))?;
        let row: Vec<String> = record.iter().map(str::to_string).collect();
        if row.len() == 1 && row[0].trim().is_empty() {
            continue;
        }
        rows.push(row);
    }
    Ok(rows)
}

/// Header cells the known exports use, folded to this vault's fields.
fn header_key(cell: &str) -> Option<&'static str> {
    Some(match cell {
        "title" | "name" => "title",
        "url" | "urls" | "website" | "login_uri" => "url",
        "username" | "login_username" => "username",
        "password" | "login_password" => "password",
        "notes" | "note" => "notes",
        "otpauth" | "totp" | "login_totp" => "totp",
        "archived" => "archived",
        "type" => "type",
        "favorite" | "tags" | "folder" | "fields" | "reprompt" => "ignored",
        _ => return None,
    })
}

const APPLE_HEADER: &str = "title,url,username,password,notes,otpauth";
const ONEPW_HEADER: &str = "title,url,username,password,otpauth,favorite,archived,tags,notes";
const CHROME_HEADER: &str = "name,url,username,password,note";
const BITWARDEN_HEADER: &str = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp";

fn parse_csv(text: &str) -> Result<Parsed, Failure> {
    let rows = csv_rows(text)?;
    let header: Vec<String> = rows
        .first()
        .map(|row| row.iter().map(|h| h.trim().to_lowercase()).collect())
        .unwrap_or_default();
    let joined = header.join(",");
    let mapped: Vec<Option<&str>> = header.iter().map(|h| header_key(h)).collect();
    let has = |key: &str| mapped.contains(&Some(key));
    if !(has("title") && has("url") && has("username") && has("password")) {
        return Err(usage(
            "this doesn't look like a passwords export. Expected the CSV that Apple Passwords, 1Password, Chrome or Bitwarden writes, with Title, URL, Username and Password columns",
        ));
    }
    let source = match joined.as_str() {
        APPLE_HEADER => "Apple Passwords",
        ONEPW_HEADER => "1Password",
        CHROME_HEADER => "Chrome",
        BITWARDEN_HEADER => "Bitwarden",
        _ => "CSV",
    };
    let mut parsed = Parsed {
        source: source.into(),
        items: Vec::new(),
        skipped: Vec::new(),
    };
    for row in rows.iter().skip(1) {
        let mut record: Map<String, Value> = Map::new();
        for (cell, key) in row.iter().zip(&mapped) {
            if let Some(key) = key
                && !record.contains_key(*key)
            {
                record.insert((*key).into(), json!(cell));
            }
        }
        let get = |key: &str| {
            record
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let title = get("title").trim().to_string();
        // Bitwarden's CSV carries secure notes too: a note is a note.
        if get("type") == "note" {
            let mut item = blank(NOTE, &title);
            item.raw.notes = Some(get("notes")).filter(|n| !n.is_empty());
            push_other(&mut parsed, item, None);
            continue;
        }
        if !get("type").is_empty() && get("type") != "login" {
            parsed.skipped.push(Skipped {
                title: if title.is_empty() {
                    "(untitled)".into()
                } else {
                    title
                },
                reason: "not a login".into(),
                vault: None,
                group: None,
            });
            continue;
        }
        let url = get("url").trim().to_string();
        let username = get("username").trim().to_string();
        let password = get("password");
        if title.is_empty() && url.is_empty() && username.is_empty() && password.is_empty() {
            continue;
        }
        if truthy(&get("archived")) {
            skip(&mut parsed, &title, "archived in 1Password", None);
            continue;
        }
        // 1Password's CSV lists its cards with none of their fields.
        if source == "1Password" && url.is_empty() && username.is_empty() && password.is_empty() {
            skip(
                &mut parsed,
                &title,
                "has no login fields; a 1Password CSV carries no card details, so export a 1PUX to bring a card",
                None,
            );
            continue;
        }
        // Bitwarden's CSV may list several sites in one cell.
        let urls: Vec<String> = url
            .split(',')
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(String::from)
            .collect();
        login_row(
            &mut parsed,
            &title,
            &urls,
            &username,
            &password,
            &get("totp"),
            &get("notes"),
            None,
            Vec::new(),
        );
    }
    Ok(parsed)
}

fn truthy(cell: &str) -> bool {
    matches!(cell.trim().to_lowercase().as_str(), "true" | "yes" | "1")
}

fn skip<'a>(
    parsed: &'a mut Parsed,
    title: &str,
    reason: &str,
    vault: Option<Source>,
) -> &'a mut Skipped {
    parsed.skipped.push(Skipped {
        title: if title.is_empty() {
            "(untitled)".into()
        } else {
            title.into()
        },
        reason: reason.into(),
        vault,
        group: None,
    });
    parsed.skipped.last_mut().expect("just pushed")
}

fn blank(kind: u8, title: &str) -> Item {
    Item {
        id: String::new(),
        revision: 0,
        sites: Vec::new(),
        other_top_sites: Vec::new(),
        raw: Raw {
            kind,
            name: title.to_string(),
            ..Raw::default()
        },
    }
}

/// What one address in an export names.
enum Address {
    /// A website: the address as `https://host…`, and its registrable domain.
    Web(String, String),
    /// An Android app, by its package name.
    Android(String),
    Unreadable,
}

const ANDROID_APP: &str = "Saved for an Android app";

/// Reads an address: an `http(s)` URL or a bare host is a site, an
/// Android app's address an app; any other scheme is neither.
fn read_address(raw: &str) -> Address {
    if let Some(package) = sites::android_app(raw) {
        return Address::Android(package.to_string());
    }
    let address = match raw.split_once("://") {
        Some((scheme, _))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            raw.to_string()
        }
        Some(_) => return Address::Unreadable,
        None => format!("https://{raw}"),
    };
    match sites::registrable(&address) {
        Ok(domain) => Address::Web(address, domain),
        Err(_) => Address::Unreadable,
    }
}

/// Why an Android app's login is set aside, with the site its package
/// name suggests (`com.dropbox.android`: dropbox.com) for the owner to
/// judge; latch never files it there itself.
fn android_reason(package: &str) -> String {
    let reversed: Vec<&str> = package.split('.').rev().collect();
    let under = sites::registrable(&reversed.join("."))
        .map(|site| format!(" under {site}"))
        .unwrap_or_default();
    format!(
        "saved for the Android app {package}, not a website; add it by hand{under} if you use it there"
    )
}

/// The last mile every login row walks: sites read (one bad one does not
/// sink the rest), a title from the site if it has none, the key checked.
#[allow(clippy::too_many_arguments)]
fn login_row(
    parsed: &mut Parsed,
    title: &str,
    urls: &[String],
    username: &str,
    password: &str,
    totp: &str,
    notes: &str,
    vault: Option<Source>,
    mut warnings: Vec<String>,
) {
    // A cell may hold several addresses, one to a line.
    let addresses: Vec<Address> = urls
        .iter()
        .flat_map(|u| u.lines())
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(read_address)
        .collect();
    if addresses.is_empty() {
        skip(
            parsed,
            title,
            "has no website address; add it by hand as a new item if you still use it",
            vault,
        );
        return;
    }
    let read: Vec<(String, String)> = addresses
        .iter()
        .filter_map(|a| match a {
            Address::Web(url, domain) => Some((url.clone(), domain.clone())),
            _ => None,
        })
        .collect();
    if read.is_empty() {
        let package = addresses.iter().find_map(|a| match a {
            Address::Android(package) => Some(package),
            _ => None,
        });
        match package {
            Some(package) => {
                skip(parsed, title, &android_reason(package), vault).group = Some(ANDROID_APP);
            }
            None => {
                skip(
                    parsed,
                    title,
                    "its website address could not be read",
                    vault,
                );
            }
        }
        return;
    }
    // An app's address beside a website's is left off without a word.
    if addresses.iter().any(|a| matches!(a, Address::Unreadable)) {
        warnings.push("one of its website addresses could not be read and was left off".into());
    }
    let host = url::Url::parse(&read[0].0)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    let title = if title.is_empty() {
        host
    } else {
        title.to_string()
    };
    if password.is_empty() {
        warnings.push("the export holds no password for it".into());
    }
    let totp = totp.trim();
    let totp = if totp.is_empty() {
        ""
    } else if Params::parse(totp).is_ok() {
        totp
    } else {
        warnings.push("its one-time password key could not be read and was not imported".into());
        ""
    };
    let mut item = blank(LOGIN, &title);
    let mut domains: Vec<String> = Vec::new();
    for (_, domain) in &read {
        if !domains.contains(domain) {
            domains.push(domain.clone());
        }
    }
    item.sites = domains;
    item.raw.notes = Some(notes.to_string()).filter(|n| !n.is_empty());
    item.raw.login = Some(Login {
        username: Some(username.to_string()).filter(|u| !u.is_empty()),
        password: Some(password.to_string()).filter(|p| !p.is_empty()),
        totp: Some(totp.to_string()).filter(|t| !t.is_empty()),
        uris: read
            .iter()
            .map(|(u, _)| Uri {
                uri: Some(u.clone()),
            })
            .collect(),
    });
    parsed.items.push(Imported {
        url: read[0].0.clone(),
        item,
        warnings,
        vault,
        duplicate: false,
        update: None,
    });
}

/// A card, identity or note that came along.
fn push_other(parsed: &mut Parsed, item: Item, vault: Option<Source>) {
    parsed.items.push(Imported {
        item,
        url: String::new(),
        warnings: Vec::new(),
        vault,
        duplicate: false,
        update: None,
    });
}

/// The JSON behind 1Password's "Copy item JSON": logins only.
fn parse_onepassword_item(item: &Value) -> Result<Parsed, Failure> {
    let (Some(overview), Some(details)) = (item.get("overview"), item.get("details")) else {
        return Err(usage(
            "that JSON is not a 1Password item; expected the shape \"Copy item JSON\" produces",
        ));
    };
    if let Some(template) = item["templateUuid"].as_str()
        && template != "001"
    {
        return Err(usage(
            "only logins can be imported, and this 1Password item is a different type",
        ));
    }
    let title = overview["title"].as_str().unwrap_or("").trim().to_string();
    if title.is_empty() {
        return Err(usage("this 1Password item has no title"));
    }
    let fields = details["fields"].as_array().cloned().unwrap_or_default();
    let named = |want: &str| {
        fields
            .iter()
            .find(|f| f["designation"] == want)
            .or_else(|| fields.iter().find(|f| f["name"] == want))
            .and_then(|f| f["value"].as_str().map(str::to_string))
    };
    let (password, username) = (named("password"), named("username"));
    if password.is_none() && username.is_none() {
        return Err(usage(
            "this 1Password item has no username or password fields, so it does not look like a login",
        ));
    }
    // The key lives in a section field: named TOTP_<id>, or labelled
    // "one-time password" (labels are translated, the name is surer).
    let mut totp = String::new();
    for section in details["sections"].as_array().into_iter().flatten() {
        for field in section["fields"].as_array().into_iter().flatten() {
            let named_totp = field["n"]
                .as_str()
                .is_some_and(|n| n.to_uppercase().starts_with("TOTP_"));
            let labelled = field["t"].as_str().is_some_and(one_time_password);
            if (named_totp || labelled)
                && let Some(v) = field["v"].as_str().filter(|v| !v.trim().is_empty())
            {
                totp = v.trim().to_string();
            }
        }
    }
    let mut urls: Vec<String> = overview["URLs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u["u"].as_str())
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .collect();
    if urls.is_empty()
        && let Some(url) = overview["url"].as_str().filter(|u| !u.trim().is_empty())
    {
        urls.push(url.trim().to_string());
    }
    let mut parsed = Parsed {
        source: "1Password item".into(),
        items: Vec::new(),
        skipped: Vec::new(),
    };
    if urls.is_empty() {
        skip(
            &mut parsed,
            &title,
            "has no website address; add it by hand as a new item instead",
            None,
        );
        return Ok(parsed);
    }
    let notes = details["notesPlain"].as_str().unwrap_or("");
    login_row(
        &mut parsed,
        &title,
        &urls,
        &username.unwrap_or_default(),
        &password.unwrap_or_default(),
        &totp,
        notes,
        None,
        Vec::new(),
    );
    Ok(parsed)
}

fn one_time_password(label: &str) -> bool {
    let label = label.to_lowercase();
    ["one-time password", "one time password", "onetime password"]
        .iter()
        .any(|l| label.contains(l))
}

/// What a 1Password category is called when it is set aside.
fn category_name(category: &str) -> &'static str {
    match category {
        "002" => "a credit card",
        "003" => "a secure note",
        "004" => "an identity",
        "005" => "a saved password",
        "006" => "a document",
        "100" => "a software license",
        "101" => "a bank account",
        "110" => "a server",
        "111" => "an email account",
        "112" => "an API credential",
        "114" => "an SSH key",
        "115" => "a crypto wallet",
        _ => "another kind of item",
    }
}

/// An export on disk, as `parse` reads it. A 1PUX is mostly attachments,
/// which are never read: only its export.data is taken, into a zip of its
/// own, so a large export is neither held in memory nor sent whole.
pub fn read(path: &Path) -> Result<Vec<u8>, Failure> {
    let io =
        |err: std::io::Error| Failure::new(code::local_file, format!("{}: {err}", path.display()));
    let mut file = File::open(path).map_err(io)?;
    let mut lead = Vec::new();
    (&mut file).take(4).read_to_end(&mut lead).map_err(io)?;
    file.rewind().map_err(io)?;
    if lead != b"PK\x03\x04" {
        // One byte past the cap is enough for `parse` to refuse it.
        let mut bytes = Vec::new();
        file.take(MAX_IMPORT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        return Ok(bytes);
    }
    let data = export_data(file)?;
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("export.data", stored)
        .and_then(|()| Ok(zip.write_all(&data)?))
        .map_err(|_| usage(NOT_1PUX))?;
    Ok(zip.finish().map_err(|_| usage(NOT_1PUX))?.into_inner())
}

/// 1PUX: a zip holding `export.data`, items nested in vaults in accounts.
pub fn parse_1pux(bytes: &[u8]) -> Result<Parsed, Failure> {
    let data = export_data(Cursor::new(bytes))?;
    let root: Value = serde_json::from_slice(&data).map_err(|_| usage(NOT_1PUX))?;
    let Some(accounts) = root["accounts"].as_array() else {
        return Err(usage(NOT_1PUX));
    };
    let mut parsed = Parsed {
        source: "1Password".into(),
        items: Vec::new(),
        skipped: Vec::new(),
    };
    for account in accounts {
        for vault in account["vaults"].as_array().into_iter().flatten() {
            let name = vault["attrs"]["name"].as_str().unwrap_or("").trim();
            let name = if name.is_empty() { "Vault" } else { name }.to_string();
            let id = vault["attrs"]["uuid"].as_str().unwrap_or("").trim();
            let from = Source {
                id: if id.is_empty() {
                    name.clone()
                } else {
                    id.to_string()
                },
                name,
            };
            for item in vault["items"].as_array().into_iter().flatten() {
                onepux_item(&mut parsed, item, &from);
            }
        }
    }
    Ok(parsed)
}

/// A 1PUX's export.data, its one entry that holds items; nothing else in
/// the zip is read. It is bounded before it is read: its declared and its
/// compressed size must both be under 64 MiB (a declared size of zero is
/// no bound at all), and the read stops at the bound whatever the header
/// says, so neither a lying header nor a zip bomb runs away with memory.
fn export_data(reader: impl Read + Seek) -> Result<Vec<u8>, Failure> {
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| usage(NOT_1PUX))?;
    let mut entry = zip.by_name("export.data").map_err(|_| usage(NOT_1PUX))?;
    if entry.size() == 0 {
        return Err(usage(NOT_1PUX));
    }
    if entry.size() > MAX_INFLATED_BYTES || entry.compressed_size() > MAX_INFLATED_BYTES {
        return Err(usage("that export is too large to read"));
    }
    let declared = entry.size();
    let mut data = Vec::new();
    (&mut entry)
        .take(declared + 1)
        .read_to_end(&mut data)
        .map_err(|_| usage(NOT_1PUX))?;
    if data.len() as u64 != declared {
        return Err(usage(NOT_1PUX));
    }
    Ok(data)
}

fn onepux_item(parsed: &mut Parsed, item: &Value, from: &Source) {
    let raw_title = item["overview"]["title"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let vault = Some(from.clone());
    if item["state"] == "archived" {
        skip(parsed, &raw_title, "archived in 1Password", vault);
        return;
    }
    let category = item["categoryUuid"].as_str().unwrap_or("");
    if category == "002" {
        onepux_card(parsed, item, &raw_title, vault);
        return;
    }
    if category != "001" {
        let reason = format!("{}, not a login", category_name(category));
        skip(parsed, &raw_title, &reason, vault);
        return;
    }
    let overview = &item["overview"];
    let mut urls: Vec<String> = overview["urls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u["url"].as_str())
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .collect();
    if urls.is_empty()
        && let Some(url) = overview["url"].as_str().filter(|u| !u.trim().is_empty())
    {
        urls.push(url.trim().to_string());
    }
    let details = &item["details"];
    let designated = |want: &str| {
        details["loginFields"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f["designation"] == want)
            .and_then(|f| f["value"].as_str())
            .unwrap_or("")
            .to_string()
    };
    let mut totp = String::new();
    for section in details["sections"].as_array().into_iter().flatten() {
        for field in section["fields"].as_array().into_iter().flatten() {
            let looks = field["id"]
                .as_str()
                .is_some_and(|i| i.to_uppercase().starts_with("TOTP_"))
                || field["title"].as_str().is_some_and(one_time_password);
            let value = &field["value"];
            let candidate = value["totp"]
                .as_str()
                .filter(|t| !t.is_empty())
                .or(if looks {
                    value["concealed"].as_str()
                } else {
                    None
                })
                .unwrap_or("");
            if !candidate.trim().is_empty() {
                totp = candidate.trim().to_string();
            }
        }
    }
    login_row(
        parsed,
        &raw_title,
        &urls,
        designated("username").trim(),
        &designated("password"),
        &totp,
        details["notesPlain"].as_str().unwrap_or(""),
        vault,
        Vec::new(),
    );
}

/// A 1PUX credit card as a vault card: its cardholder, brand, number,
/// code and expiry, from the fields 1Password names them by.
fn onepux_card(parsed: &mut Parsed, item: &Value, title: &str, vault: Option<Source>) {
    let mut card = blank(
        CARD,
        if title.is_empty() {
            "(untitled)"
        } else {
            title
        },
    );
    let mut warnings = Vec::new();
    let mut put = |label: &str, value: &str| {
        let _ = card.raw.set(label, value.trim());
    };
    for section in item["details"]["sections"].as_array().into_iter().flatten() {
        for field in section["fields"].as_array().into_iter().flatten() {
            let value = &field["value"];
            match field["id"].as_str().unwrap_or("") {
                "cardholder" => put("cardholder name", value["string"].as_str().unwrap_or("")),
                "type" => put(
                    "brand",
                    &card_brand(value["creditCardType"].as_str().unwrap_or("")),
                ),
                "ccnum" => put(
                    "number",
                    &value["creditCardNumber"]
                        .as_str()
                        .unwrap_or("")
                        .replace([' ', '-'], ""),
                ),
                "cvv" => put("code", value["concealed"].as_str().unwrap_or("")),
                // YYYYMM, as 1Password writes a month and year.
                "expiry" => match value["monthYear"].as_u64() {
                    Some(at) if (1..=12).contains(&(at % 100)) => {
                        put("expiry month", &(at % 100).to_string());
                        put("expiry year", &(at / 100).to_string());
                    }
                    _ => warnings
                        .push("its expiry date could not be read and was left off".to_string()),
                },
                _ => {}
            }
        }
    }
    if card.raw.get("number").is_none() {
        warnings.push("the export holds no card number for it".into());
    }
    card.raw.notes = item["details"]["notesPlain"]
        .as_str()
        .map(str::to_string)
        .filter(|n| !n.is_empty());
    parsed.items.push(Imported {
        item: card,
        url: String::new(),
        warnings,
        vault,
        duplicate: false,
        update: None,
    });
}

/// A card's brand as Bitwarden names it, from 1Password's card type.
fn card_brand(kind: &str) -> String {
    match kind.to_lowercase().as_str() {
        "visa" | "visaelectron" => "Visa".into(),
        "mc" | "mastercard" => "Mastercard".into(),
        "amex" => "Amex".into(),
        "discover" => "Discover".into(),
        "diners" => "Diners Club".into(),
        "jcb" => "JCB".into(),
        "maestro" => "Maestro".into(),
        "unionpay" => "UnionPay".into(),
        _ => kind.to_string(),
    }
}

/// Bitwarden's unencrypted JSON export: its items are already this
/// vault's shape. Logins need a site; cards, identities and notes come as
/// they are; anything else is set aside.
fn parse_bitwarden_json(root: &Value) -> Result<Parsed, Failure> {
    if root["encrypted"] == true {
        return Err(usage(
            "that Bitwarden export is encrypted; export it again as unencrypted JSON",
        ));
    }
    let Some(items) = root["items"].as_array() else {
        return Err(usage("that JSON is not a Bitwarden export"));
    };
    let mut parsed = Parsed {
        source: "Bitwarden".into(),
        items: Vec::new(),
        skipped: Vec::new(),
    };
    for value in items {
        let title = value["name"].as_str().unwrap_or("").trim().to_string();
        let Ok(raw) = serde_json::from_value::<Raw>(value.clone()) else {
            skip(&mut parsed, &title, "its fields could not be read", None);
            continue;
        };
        match raw.kind {
            LOGIN => {
                let login = raw.login.clone().unwrap_or_default();
                let urls: Vec<String> = login.uris.iter().filter_map(|u| u.uri.clone()).collect();
                let before = parsed.items.len();
                login_row(
                    &mut parsed,
                    &title,
                    &urls,
                    login.username.as_deref().unwrap_or(""),
                    login.password.as_deref().unwrap_or(""),
                    login.totp.as_deref().unwrap_or(""),
                    raw.notes.as_deref().unwrap_or(""),
                    None,
                    Vec::new(),
                );
                // Custom fields come along with the login.
                if let Some(imported) = parsed.items.get_mut(before) {
                    imported.item.raw.fields = raw.fields.clone();
                }
            }
            NOTE | CARD | IDENTITY => {
                let mut item = blank(raw.kind, &title);
                item.raw = Raw {
                    login: None,
                    ssh_key: None,
                    ..raw
                };
                if item.raw.name.trim().is_empty() {
                    item.raw.name = "(untitled)".into();
                }
                push_other(&mut parsed, item, None);
            }
            _ => {
                skip(
                    &mut parsed,
                    &title,
                    "an SSH key or another kind latch does not keep",
                    None,
                );
            }
        }
    }
    Ok(parsed)
}

/// The rows' logins against what the vault holds: the same title, username
/// and first site name the same item, and the secrets decide. Identical
/// secrets mark a duplicate; a changed password or key marks an update of
/// that item (pinned to its revision). One identity can mean several items
/// and several rows, so each is settled as a batch: exact matches pair off
/// first, an update happens only when one row and one item are left facing
/// each other, rows with no items left are new, and anything else is left
/// alone, saying so, rather than guessing which password to write over.
/// Marking again starts over from the rows as parsed.
pub fn mark_against(vault: &dyn Backend, parsed: &mut Parsed) -> Result<(), Failure> {
    for row in &mut parsed.items {
        row.duplicate = false;
        row.update = None;
        row.warnings.retain(|w| w != TWINS_LEFT_ALONE);
    }
    let key =
        |title: &str, username: &str, site: &str| format!("{title}\u{0}{username}\u{0}{site}");
    let held = vault.list();
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (n, row) in parsed.items.iter().enumerate() {
        if row.item.raw.kind != LOGIN {
            continue;
        }
        let username = row
            .item
            .raw
            .login
            .as_ref()
            .and_then(|l| l.username.clone())
            .unwrap_or_default();
        let k = key(
            &row.item.raw.name,
            &username,
            row.item.sites.first().map_or("", |s| s),
        );
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, rows)) => rows.push(n),
            None => groups.push((k, vec![n])),
        }
    }
    for (k, rows) in groups {
        let items: Vec<_> = held
            .iter()
            .filter(|m| m.kind == "login")
            .filter(|m| {
                key(
                    &m.title,
                    m.username.as_deref().unwrap_or(""),
                    m.sites.first().map_or("", |s| s),
                ) == k
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        let mut diffs: Vec<Vec<(bool, bool)>> = Vec::new();
        for &r in &rows {
            let login = parsed.items[r].item.raw.login.clone().unwrap_or_default();
            let mut per = Vec::new();
            for item in &items {
                per.push(vault.differs(
                    &item.item,
                    login.password.as_deref().unwrap_or(""),
                    login.totp.as_deref().unwrap_or(""),
                )?);
            }
            diffs.push(per);
        }
        let mut free = vec![true; items.len()];
        let mut unmatched = Vec::new();
        for (i, &r) in rows.iter().enumerate() {
            let exact = (0..items.len()).find(|&j| free[j] && diffs[i][j] == (false, false));
            match exact {
                Some(j) => {
                    parsed.items[r].duplicate = true;
                    free[j] = false;
                }
                None => unmatched.push(i),
            }
        }
        let left: Vec<usize> = (0..items.len()).filter(|&j| free[j]).collect();
        if unmatched.is_empty() || left.is_empty() {
            continue;
        }
        if let ([i], [j]) = (unmatched.as_slice(), left.as_slice()) {
            let (password, totp) = diffs[*i][*j];
            parsed.items[rows[*i]].update = Some(Update {
                item: items[*j].item.clone(),
                revision: items[*j].revision,
                password,
                totp,
            });
            continue;
        }
        for i in unmatched {
            let row = &mut parsed.items[rows[i]];
            row.duplicate = true;
            row.warnings.push(TWINS_LEFT_ALONE.into());
        }
    }
    // A card or note the vault already holds with every stored field the
    // same (its custom fields too) is a duplicate; anything else is new,
    // a renewed card included. Each held item answers one row.
    let mut matched: Vec<&str> = Vec::new();
    for row in &mut parsed.items {
        let kind = row.item.raw.kind;
        if kind != CARD && kind != NOTE {
            continue;
        }
        // The row as the vault would store it (a card's expiry as 04).
        let mut stored = row.item.clone();
        if stored.validate().is_err() {
            continue;
        }
        let same = held.iter().find(|m| {
            m.kind == kind_name(kind)
                && !matched.contains(&m.item.as_str())
                && vault.item(&m.item).is_some_and(|mut held| {
                    // As the vault would store it now: an older latch kept
                    // a card's number as it came.
                    let _ = held.validate();
                    held.raw == stored.raw
                        && held.sites == stored.sites
                        && held.other_top_sites == stored.other_top_sites
                })
        });
        if let Some(meta) = same {
            row.duplicate = true;
            matched.push(&meta.item);
        }
    }
    Ok(())
}

const TWINS_LEFT_ALONE: &str = "several entries share this name, username and site; left alone rather than guess which updates which";

/// What the owner is shown before picking: never a value.
pub fn preview(parsed: &Parsed) -> Value {
    let mut vaults: Vec<(Source, usize)> = Vec::new();
    let mut note = |vault: &Option<Source>, counts: bool| {
        if let Some(vault) = vault {
            match vaults.iter_mut().find(|(v, _)| v.id == vault.id) {
                Some((_, n)) => *n += usize::from(counts),
                None => vaults.push((vault.clone(), usize::from(counts))),
            }
        }
    };
    for item in &parsed.items {
        note(&item.vault, true);
    }
    for skipped in &parsed.skipped {
        note(&skipped.vault, false);
    }
    let items: Vec<Value> = parsed
        .items
        .iter()
        .enumerate()
        .map(|(n, row)| {
            let login = row.item.raw.login.clone().unwrap_or_default();
            let mut changed = Vec::new();
            if let Some(update) = &row.update {
                if update.password {
                    changed.push("password");
                }
                if update.totp {
                    changed.push("totp");
                }
            }
            let mut entry = json!({
                "pick": n + 1,
                "kind": super::item::kind_name(row.item.raw.kind),
                "title": row.item.raw.name,
                "username": login.username.unwrap_or_default(),
                "url": row.url,
                "has_password": login.password.is_some(),
                "has_totp": login.totp.is_some(),
                "warnings": row.warnings,
                "duplicate": row.duplicate,
                "changed": changed,
            });
            if let Some(vault) = &row.vault {
                entry["vault"] = json!(vault);
            }
            entry
        })
        .collect();
    json!({
        "source": parsed.source,
        "expect": expect(parsed),
        "items": items,
        "skipped": parsed.skipped,
        "vaults": vaults.iter().map(|(v, n)| json!({"id": v.id, "name": v.name, "items": n})).collect::<Vec<_>>(),
    })
}

/// What a pick would do, as a digest: each row as the preview numbers it
/// (kind, title, username, first site) and what the vault made of it
/// (new, a duplicate, or an update of which item at which revision and of
/// which secrets). Never a value. A later run of the same export gets the
/// same digest only if no row would now touch the vault differently.
pub fn expect(parsed: &Parsed) -> String {
    let rows: Vec<Value> = parsed
        .items
        .iter()
        .map(|row| {
            let username = row
                .item
                .raw
                .login
                .as_ref()
                .and_then(|l| l.username.as_deref());
            let update = row
                .update
                .as_ref()
                .map(|u| json!([u.item, u.revision, u.password, u.totp]));
            json!([
                row.item.raw.kind,
                row.item.raw.name,
                username,
                row.item.sites.first(),
                row.duplicate,
                update,
            ])
        })
        .collect();
    let rows = serde_json::to_string(&rows).expect("serializes");
    crate::state::to_hex(&<sha2::Sha256 as sha2::Digest>::digest(rows.as_bytes()))
}

/// Saves the picked rows only if, read again in the same vault transaction
/// as the save, every row still means what the preview that gave `expected`
/// showed; otherwise refuses with nothing saved.
pub fn commit_expecting(
    vault: &mut dyn Backend,
    parsed: &mut Parsed,
    picks: &[usize],
    expected: &str,
) -> Result<Outcome, Failure> {
    mark_against(vault, parsed)?;
    check(parsed, expected)?;
    Ok(commit(vault, parsed, picks))
}

fn check(parsed: &Parsed, expected: &str) -> Result<(), Failure> {
    let now = expect(parsed);
    if now == expected {
        return Ok(());
    }
    let mut refused = Failure::new(
        code::stale_revision,
        "the vault or the export changed since the preview; nothing was saved".into(),
    );
    refused.next = Some("preview it again, then pick with its expect".into());
    refused.details = json!({"expect": now});
    Err(refused)
}

#[derive(Serialize, Debug, PartialEq, Default)]
pub struct Outcome {
    pub saved: usize,
    pub updated: usize,
    pub duplicates: usize,
    pub failed: Vec<Skipped>,
}

/// Saves the picked rows (1-based, as the preview numbers them). A
/// duplicate is left alone; an update edits only the secrets that changed,
/// at the revision read when the rows were marked. One bad row does not
/// sink the rest.
pub fn commit(vault: &mut dyn Backend, parsed: &Parsed, picks: &[usize]) -> Outcome {
    let mut outcome = Outcome::default();
    // The rows saved or updated, written to the vault once at the end.
    let mut done: Vec<&Imported> = Vec::new();
    vault.hold_saves();
    for &pick in picks {
        let Some(row) = pick.checked_sub(1).and_then(|n| parsed.items.get(n)) else {
            outcome.failed.push(Skipped {
                title: format!("#{pick}"),
                reason: "there is no such row".into(),
                vault: None,
                group: None,
            });
            continue;
        };
        if row.duplicate {
            outcome.duplicates += 1;
            continue;
        }
        let fail = |outcome: &mut Outcome, failure: Failure| {
            outcome.failed.push(Skipped {
                title: row.item.raw.name.clone(),
                reason: failure.message,
                vault: row.vault.clone(),
                group: None,
            });
        };
        if let Some(update) = &row.update {
            let Some(current) = vault.item(&update.item) else {
                fail(
                    &mut outcome,
                    Failure::new(code::gone, "the item is gone from the vault".into()),
                );
                continue;
            };
            let mut edited = current;
            let incoming = row.item.raw.login.clone().unwrap_or_default();
            let login = edited.raw.login.get_or_insert_with(Login::default);
            if update.password {
                login.password = incoming.password;
            }
            if update.totp {
                login.totp = incoming.totp;
            }
            match vault.update(edited, update.revision) {
                Ok(_) => {
                    outcome.updated += 1;
                    done.push(row);
                }
                Err(failure) if failure.code == "stale_revision" => fail(
                    &mut outcome,
                    Failure::new(
                        code::stale_revision,
                        "the item changed somewhere else since this import was read".into(),
                    ),
                ),
                Err(failure) => fail(&mut outcome, failure),
            }
            continue;
        }
        match vault.add(row.item.clone()) {
            Ok(_) => {
                outcome.saved += 1;
                done.push(row);
            }
            Err(failure) => fail(&mut outcome, failure),
        }
    }
    // Nothing was written: each row that would have been fails with why.
    if let Err(failure) = vault.save_held() {
        outcome.saved = 0;
        outcome.updated = 0;
        for row in done {
            outcome.failed.push(Skipped {
                title: row.item.raw.name.clone(),
                reason: failure.message.clone(),
                vault: row.vault.clone(),
                group: None,
            });
        }
    }
    outcome
}

#[cfg(test)]
mod tests;
