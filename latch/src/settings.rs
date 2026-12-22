//! `latch settings`: this machine's own choices for its host, kept in
//! `<state-dir>/settings.json`. A host reads them when it starts and
//! watches the file while it runs, so a change needs no restart and no
//! host at all; `serve -d --again` replays its flags, never these. See `keep_awake.rs`.

use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::failure::{Failure, code};
use crate::state::{StateDir, write_private};

pub const FILE: &str = "settings.json";

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// The host keeps this machine from idle sleep while it serves.
    #[serde(default)]
    pub keep_awake: bool,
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
pub fn set(
    state: &StateDir,
    keep_awake: Option<bool>,
    display_awake: Option<DisplayAwake>,
) -> Result<Value, Failure> {
    state.create()?;
    // A concurrent save from Host Settings must preserve the other choice.
    let lock_path = state.path.join("settings.lock");
    let failed = |err| Failure::new(code::state_io, format!("{}: {err}", lock_path.display()));
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(failed)?;
    lock.lock().map_err(failed)?;
    let mut settings = load(&state.path)?;
    if let Some(on) = keep_awake {
        settings.keep_awake = on;
    }
    if let Some(mode) = display_awake {
        settings.display_awake = mode;
    }
    let path = state.path.join(FILE);
    let text = serde_json::to_string_pretty(&settings).expect("settings serialize") + "\n";
    write_private(&path, text.as_bytes())
        .map_err(|err| Failure::new(code::state_io, format!("{}: {err}", path.display())))?;
    Ok(json!({"settings": settings, "next": "latch status --local"}))
}
