//! `latch settings`: this machine's own choices for its host, kept in
//! `<state-dir>/settings.json`. A host reads them when it starts and
//! watches the file while it runs, so a change needs no restart and no
//! host at all; `serve -d --again` replays its flags, never these. See `keep_awake.rs`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{OnOff, SettingsCommand};
use crate::failure::{Failure, code};
use crate::state::{StateDir, write_private};

pub const FILE: &str = "settings.json";

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// The host keeps this machine from idle sleep while it serves.
    #[serde(default)]
    pub keep_awake: bool,
    #[serde(default)]
    pub require_google_account: bool,
    #[serde(default)]
    pub display_awake: DisplayAwake,
}

#[derive(clap::ValueEnum, Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DisplayAwake {
    #[default]
    Safari,
    Always,
}

/// The settings saved in `dir`; the defaults if there are none yet.
pub fn load(dir: &Path) -> Result<Settings, Failure> {
    let path = dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|err| {
            Failure::new(
                code::bad_state,
                format!("{} is not valid: {err}", path.display()),
            )
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(err) => Err(Failure::new(
            code::bad_state,
            format!("{}: {err}", path.display()),
        )),
    }
}

/// `settings set`: saves the choice, before login too. That it is saved
/// is all this says; whether the host holds it is `status --local`'s.
pub fn set(state: &StateDir, command: SettingsCommand) -> Result<Value, Failure> {
    let SettingsCommand::Set {
        keep_awake,
        display_awake,
        require_google_account,
    } = command;
    state.create()?;
    // A concurrent save from Host Settings must preserve the other choice.
    let lock_path = state.path.join("settings.lock");
    let _lock = crate::state::lock_private(&lock_path)
        .map_err(|err| Failure::new(code::state_io, format!("{}: {err}", lock_path.display())))?;
    let mut settings = load(&state.path)?;
    let on = |value| value == OnOff::On;
    settings.keep_awake = keep_awake.map(on).unwrap_or(settings.keep_awake);
    settings.display_awake = display_awake.unwrap_or(settings.display_awake);
    settings.require_google_account = require_google_account
        .map(on)
        .unwrap_or(settings.require_google_account);
    let path = state.path.join(FILE);
    let text = serde_json::to_string_pretty(&settings).expect("settings serialize") + "\n";
    write_private(&path, text.as_bytes())
        .map_err(|err| Failure::new(code::state_io, format!("{}: {err}", path.display())))?;
    Ok(json!({"settings": settings, "next": "latch status --local"}))
}
