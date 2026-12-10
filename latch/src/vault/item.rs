//! Vault items. The values are kept in Bitwarden's item shape (`Raw`), the
//! shape rbw and Bitwarden's own JSON export use, so field names, custom
//! fields and the classifier's rules carry over unchanged. Around it, what
//! only latch knows: the item's id and revision, and the sites it may fill
//! on.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::dates;
use super::sites;
use crate::failure::{Failure, code};

/// Bitwarden's item types; latch keeps the first four.
pub const LOGIN: u8 = 1;
pub const NOTE: u8 = 2;
pub const CARD: u8 = 3;
pub const IDENTITY: u8 = 4;
pub const SSH_KEY: u8 = 5;

/// One item's values, in Bitwarden's JSON shape.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Raw {
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<Login>,
    /// Card, identity and SSH-key parts by Bitwarden's own keys
    /// (`number`, `expMonth`, `firstName`, …); a key it does not define is
    /// kept but never classified or released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_key: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Custom>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// An authenticator key: base32, or an `otpauth://` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uris: Vec<Uri>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Uri {
    #[serde(default)]
    pub uri: Option<String>,
}

/// A custom field: type 0 text, 1 hidden, 2 boolean, 3 linked (to one of
/// the item's own slots, by Bitwarden's number for it).
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Custom {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_id: Option<u16>,
}

/// One stored item.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    /// Bumped by every change; an edit made against an older one is refused.
    pub revision: u64,
    /// A login's site, and any more it also signs in on; for a card or an
    /// identity, the optional "only on these sites" list. Each is a
    /// registrable domain (`example.com`), from what was given.
    pub sites: Vec<String>,
    /// A login's other top-level sites it may be filled under (a sign-in
    /// page embedded by another site).
    pub other_top_sites: Vec<String>,
    pub raw: Raw,
}

/// What `list` shows: a login's username, never a secret value.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Meta {
    pub item: String,
    pub revision: u64,
    pub kind: &'static str,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    pub sites: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_top_sites: Vec<String>,
    /// The item's fields by label, and whether each is secret.
    pub fields: Vec<super::classify::Field>,
    pub totp: bool,
    /// Why this login can never be filled: its every site is an Android
    /// app's (an import's `dropbox.android`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cant_fill: Option<&'static str>,
}

pub fn kind_name(kind: u8) -> &'static str {
    match kind {
        LOGIN => "login",
        NOTE => "note",
        CARD => "card",
        IDENTITY => "identity",
        SSH_KEY => "ssh_key",
        _ => "unknown",
    }
}

pub fn kind_code(name: &str) -> Option<u8> {
    match name {
        "login" => Some(LOGIN),
        "note" => Some(NOTE),
        "card" => Some(CARD),
        "identity" => Some(IDENTITY),
        _ => None,
    }
}

/// Bitwarden's keys for each item field an owner enters, by label.
const LABELS: &[(u8, &str, &str)] = &[
    (LOGIN, "username", "username"),
    (LOGIN, "password", "password"),
    (LOGIN, "totp", "totp"),
    (CARD, "cardholder name", "cardholderName"),
    (CARD, "brand", "brand"),
    (CARD, "number", "number"),
    (CARD, "expiry month", "expMonth"),
    (CARD, "expiry year", "expYear"),
    (CARD, "code", "code"),
    (IDENTITY, "title", "title"),
    (IDENTITY, "first name", "firstName"),
    (IDENTITY, "middle name", "middleName"),
    (IDENTITY, "last name", "lastName"),
    (IDENTITY, "username", "username"),
    (IDENTITY, "company", "company"),
    (IDENTITY, "ssn", "ssn"),
    (IDENTITY, "passport number", "passportNumber"),
    (IDENTITY, "license number", "licenseNumber"),
    (IDENTITY, "email", "email"),
    (IDENTITY, "phone", "phone"),
    (IDENTITY, "address1", "address1"),
    (IDENTITY, "address2", "address2"),
    (IDENTITY, "address3", "address3"),
    (IDENTITY, "city", "city"),
    (IDENTITY, "state", "state"),
    (IDENTITY, "postal code", "postalCode"),
    (IDENTITY, "country", "country"),
    (IDENTITY, "date of birth", "birthDate"),
];

/// What a fill refuses a card for lacking, where the page asks for it. A
/// cardholder name isn't among them, so a card saved without one still fills.
pub const CARD_NEEDS: [&str; 4] = ["number", "code", "expiry month", "expiry year"];

/// The labels an owner can give values for, per kind, and whether each is
/// secret, as the classifier says (so it is prompted for without echo).
pub fn entry_labels(kind: u8) -> Vec<(&'static str, bool)> {
    let mut labels: Vec<(&'static str, bool)> = LABELS
        .iter()
        .filter(|(k, _, _)| *k == kind)
        .map(|(_, label, _)| {
            let probe = Raw::from_labels(kind, "probe", &[((*label).into(), "1".into())])
                .expect("a listed label");
            // The login's key is no form field, but it holds both factors.
            let secret = *label == "totp" || super::classify::is_secret(&probe, label);
            (*label, secret)
        })
        .collect();
    labels.push(("notes", false));
    labels
}

impl Raw {
    /// An item of `kind` from values by label (`cvv` for a card's `code`).
    pub fn from_labels(kind: u8, title: &str, values: &[(String, String)]) -> Result<Raw, String> {
        let mut raw = Raw {
            kind,
            name: title.to_string(),
            ..Raw::default()
        };
        for (label, value) in values {
            if !value.is_empty() {
                raw.set(label, value)?;
            }
        }
        Ok(raw)
    }

    /// Bitwarden's key for the field `label` of this item's kind (`cvv`
    /// for a card's `code`); `notes` is every kind's.
    fn key(&self, label: &str) -> Result<&'static str, String> {
        let label = if self.kind == CARD && (label == "cvv" || label == "security code") {
            "code"
        } else {
            label
        };
        if label == "notes" {
            return Ok("notes");
        }
        LABELS
            .iter()
            .find(|(k, l, _)| *k == self.kind && *l == label)
            .map(|(_, _, key)| *key)
            .ok_or_else(|| format!("a {} has no field {label:?}", kind_name(self.kind)))
    }

    /// Sets the field `label`; an empty value clears it.
    pub fn set(&mut self, label: &str, value: &str) -> Result<(), String> {
        let key = self.key(label)?;
        let text = (!value.is_empty()).then(|| value.to_string());
        if key == "notes" {
            self.notes = text;
            return Ok(());
        }
        let part = match self.kind {
            LOGIN => {
                let login = self.login.get_or_insert_with(Login::default);
                match key {
                    "username" => login.username = text,
                    "password" => login.password = text,
                    _ => login.totp = text,
                }
                return Ok(());
            }
            CARD => self.card.get_or_insert_with(Map::new),
            _ => self.identity.get_or_insert_with(Map::new),
        };
        match text {
            Some(text) => part.insert(key.into(), Value::String(text)),
            None => part.remove(key),
        };
        Ok(())
    }

    /// The field `label` as stored, if it holds anything; the vault's own,
    /// to tell what an edit changed.
    pub fn get(&self, label: &str) -> Option<String> {
        let key = self.key(label).ok()?;
        let login = self.login.as_ref();
        let value = match (key, self.kind) {
            ("notes", _) => self.notes.clone(),
            ("username", LOGIN) => login.and_then(|l| l.username.clone()),
            ("password", LOGIN) => login.and_then(|l| l.password.clone()),
            ("totp", LOGIN) => login.and_then(|l| l.totp.clone()),
            (key, CARD) => self.card.as_ref()?.get(key)?.as_str().map(str::to_string),
            (key, _) => self
                .identity
                .as_ref()?
                .get(key)?
                .as_str()
                .map(str::to_string),
        };
        value.filter(|v| !v.is_empty())
    }
}

impl Item {
    pub fn meta(&self) -> Meta {
        let login = self.raw.login.as_ref();
        Meta {
            item: self.id.clone(),
            revision: self.revision,
            kind: kind_name(self.raw.kind),
            title: self.raw.name.clone(),
            username: login
                .and_then(|l| l.username.clone())
                .filter(|u| !u.is_empty()),
            sites: self.sites.clone(),
            other_top_sites: self.other_top_sites.clone(),
            fields: super::classify::fields(&self.raw)
                .into_iter()
                .filter(|f| !f.alias)
                .collect(),
            totp: login
                .and_then(|l| l.totp.as_deref())
                .is_some_and(|t| !t.is_empty()),
            cant_fill: self.only_for_apps().then_some("not a website"),
        }
    }

    /// Whether every site of a login was read from an Android app's
    /// address and none from a website's, as imports once filed
    /// `android://…@com.dropbox.android/` under `dropbox.android`: such a
    /// login never fills.
    fn only_for_apps(&self) -> bool {
        let Some(login) = self.raw.login.as_ref().filter(|_| self.raw.kind == LOGIN) else {
            return false;
        };
        let (mut apps, mut webs) = (Vec::new(), Vec::new());
        for address in login.uris.iter().filter_map(|u| u.uri.as_deref()) {
            if let Ok(domain) = super::sites::registrable(address) {
                match super::sites::android_app(address) {
                    Some(_) => apps.push(domain),
                    None => webs.push(domain),
                }
            }
        }
        !self.sites.is_empty()
            && self
                .sites
                .iter()
                .all(|site| apps.contains(site) && !webs.contains(site))
    }

    /// Which of `CARD_NEEDS` a card lacks.
    pub fn card_missing(&self) -> Vec<&'static str> {
        CARD_NEEDS
            .into_iter()
            .filter(|label| self.raw.kind == CARD && self.raw.get(label).is_none())
            .collect()
    }

    /// Checks an item before it is stored: one of latch's four kinds, a
    /// title, sites that read as registrable domains (a login needs one),
    /// a readable authenticator key, card number and card expiry, valid
    /// profile names.
    pub fn validate(&mut self) -> Result<(), Failure> {
        // The vault keeps a card's number as its digits alone, and its
        // expiry in its stored shape (04, 2031).
        if let Some(card) = self.raw.card.as_mut() {
            if let Some(Value::String(given)) = card.get("number").cloned() {
                card.insert("number".into(), Value::String(card_digits(&given)));
            }
            for part in ["expMonth", "expYear"] {
                if let Some(Value::String(given)) = card.get(part).cloned()
                    && let Ok(stored) = dates::expiry_part(part, &given)
                {
                    card.insert(part.into(), Value::String(stored));
                }
            }
        }
        let bad = |message: String| Failure::new(code::bad_item, message);
        if ![LOGIN, NOTE, CARD, IDENTITY].contains(&self.raw.kind) {
            return Err(bad("an item is a login, card, identity or note".into()));
        }
        if self.raw.name.trim().is_empty() {
            return Err(bad("an item needs a title".into()));
        }
        let mut domains = Vec::new();
        for site in &self.sites {
            domains.push(sites::registrable(site).map_err(bad)?);
        }
        self.sites = domains;
        let mut tops = Vec::new();
        for site in &self.other_top_sites {
            tops.push(sites::registrable(site).map_err(bad)?);
        }
        self.other_top_sites = tops;
        match self.raw.kind {
            LOGIN => {
                if self.sites.is_empty() {
                    return Err(bad(
                        "a login needs its site, or it can never be filled".into()
                    ));
                }
                if let Some(totp) = self.raw.login.as_ref().and_then(|l| l.totp.as_deref())
                    && !totp.is_empty()
                {
                    super::totp::Params::parse(totp).map_err(bad)?;
                }
            }
            NOTE => {
                if !self.sites.is_empty() || !self.other_top_sites.is_empty() {
                    return Err(bad("a note fills on any site; it takes no site list".into()));
                }
            }
            _ => {
                if !self.other_top_sites.is_empty() {
                    return Err(bad("only a login takes other top-level sites".into()));
                }
            }
        }
        if self.raw.kind == CARD
            && let Some(card) = &self.raw.card
        {
            if let Some(number) = card.get("number").and_then(Value::as_str)
                && !number.is_empty()
                && !(number.len() >= 12
                    && number.len() <= 19
                    && number.chars().all(|c| c.is_ascii_digit()))
            {
                return Err(bad(
                    "a card number is 12 to 19 digits (spaces and dashes between them are fine)"
                        .into(),
                ));
            }
            for part in ["expMonth", "expYear"] {
                if let Some(value) = card.get(part).and_then(Value::as_str)
                    && !value.is_empty()
                {
                    dates::expiry_part(part, value).map_err(bad)?;
                }
            }
        }
        Ok(())
    }
}

/// A card number as the vault keeps it and a fill types it: without the
/// spaces and dashes a person or a site puts between its digits.
pub fn card_digits(number: &str) -> String {
    number
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_filed_only_under_an_android_app_is_flagged_in_the_list() {
        const APP: &str = "android://Jzj5T2E45Hb33D-lk-EHZVCrb7a064dEicTwrTYQYBCH5eqmA3e4A==@com.dropbox.android/";
        let login = |sites: &[&str], uris: &[&str]| Item {
            id: "v1".into(),
            revision: 1,
            sites: sites.iter().map(|s| s.to_string()).collect(),
            other_top_sites: vec![],
            raw: Raw {
                kind: LOGIN,
                name: "Dropbox".into(),
                login: Some(Login {
                    uris: uris
                        .iter()
                        .map(|u| Uri {
                            uri: Some(u.to_string()),
                        })
                        .collect(),
                    ..Login::default()
                }),
                ..Raw::default()
            },
        };
        let flag = |sites: &[&str], uris: &[&str]| {
            serde_json::to_value(login(sites, uris).meta()).unwrap()["cant_fill"].clone()
        };
        assert_eq!(flag(&["dropbox.android"], &[APP]), "not a website");
        assert_eq!(
            flag(
                &["dropbox.android", "android.gm"],
                &[APP, "androidapp://com.google.android.gm"]
            ),
            "not a website"
        );
        // A site the owner added, or one a website's address names, fills.
        for (sites, uris) in [
            (&["dropbox.android", "dropbox.com"][..], &[APP][..]),
            (&["dropbox.com"][..], &["https://www.dropbox.com"][..]),
            (&["dropbox.com"][..], &[][..]),
            (
                &["dropbox.android"][..],
                &["https://www.dropbox.android"][..],
            ),
        ] {
            assert!(flag(sites, uris).is_null(), "{sites:?} {uris:?}");
        }
    }

    #[test]
    fn entry_labels_are_secret_as_the_classifier_says() {
        let card = entry_labels(CARD);
        let secret: Vec<&str> = card.iter().filter(|(_, s)| *s).map(|(l, _)| *l).collect();
        assert_eq!(secret, ["number", "code"]);
        let identity = entry_labels(IDENTITY);
        let secret: Vec<&str> = identity
            .iter()
            .filter(|(_, s)| *s)
            .map(|(l, _)| *l)
            .collect();
        assert_eq!(secret, ["ssn", "passport number"]);
        let login = entry_labels(LOGIN);
        let secret: Vec<&str> = login.iter().filter(|(_, s)| *s).map(|(l, _)| *l).collect();
        assert_eq!(secret, ["password", "totp"]);
    }

    #[test]
    fn a_card_number_is_kept_as_its_digits_and_must_be_12_to_19() {
        let card = |number: &str| Item {
            id: String::new(),
            revision: 0,
            sites: vec![],
            other_top_sites: vec![],
            raw: Raw::from_labels(CARD, "Visa", &[("number".to_string(), number.to_string())])
                .unwrap(),
        };
        let mut spaced = card(" 4242 4242 4242 4242");
        spaced.validate().unwrap();
        assert_eq!(
            spaced.raw.get("number").as_deref(),
            Some("4242424242424242")
        );
        let mut dashed = card("4242-4242-4242-4242");
        dashed.validate().unwrap();
        assert_eq!(
            dashed.raw.get("number").as_deref(),
            Some("4242424242424242")
        );
        for bad in ["abc", "123", "4242 4242 4242 4242 4242"] {
            let refused = card(bad).validate().unwrap_err();
            assert_eq!(refused.code, "bad_item", "{bad}");
            assert!(
                refused.message.contains("12 to 19 digits"),
                "{bad}: {}",
                refused.message
            );
        }
    }

    #[test]
    fn an_item_is_built_from_labels_and_checked() {
        let values = [
            ("number".to_string(), "4111111111111111".to_string()),
            ("cvv".to_string(), "737".to_string()),
            ("expiry month".to_string(), "4".to_string()),
            ("expiry year".to_string(), "31".to_string()),
        ];
        let raw = Raw::from_labels(CARD, "Visa", &values).unwrap();
        let mut item = Item {
            id: String::new(),
            revision: 0,
            sites: vec![],
            other_top_sites: vec![],
            raw,
        };
        item.validate().unwrap();
        assert_eq!(
            super::super::classify::read(&item.raw, "expiry").as_deref(),
            Some("2031-04")
        );
        assert_eq!(
            super::super::classify::read(&item.raw, "code").as_deref(),
            Some("737")
        );
        assert!(Raw::from_labels(CARD, "Visa", &[("ssn".into(), "x".into())]).is_err());
        let mut edited = item.raw.clone();
        edited.set("cvv", "").unwrap();
        edited.set("cardholder name", "A Lovelace").unwrap();
        assert_eq!(edited.get("code"), None);
        assert_eq!(edited.get("cardholder name").as_deref(), Some("A Lovelace"));
        assert_eq!(edited.get("number").as_deref(), Some("4111111111111111"));
        let mut siteless = Item {
            raw: Raw::from_labels(LOGIN, "Mail", &[]).unwrap(),
            ..item.clone()
        };
        assert!(
            siteless
                .validate()
                .unwrap_err()
                .message
                .contains("its site")
        );
    }
}
