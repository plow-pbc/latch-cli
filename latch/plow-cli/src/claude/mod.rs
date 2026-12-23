//! Plow chat in Claude Code.
//!
//! `plow install claude` installs plow's plugin, whose manifest declares
//! `plow mcp claude` as its MCP server. Claude Code starts one server per
//! session.
//!
//! In each folder, the first session's server takes the folder's lock and
//! receives every chat of the agent (see `receiving`). It offers a chat's
//! waiting inbound messages, one turn at a time, to the plugin's module
//! (`claude/plow/hooks/deliver.ts`), which takes it through the internal
//! `inbox` tool, submits it as the plugin's prompt and acknowledges it once
//! the prompt's turn starts. A chat's cursor moves only on that
//! acknowledgement.

mod inbox;
mod install;
#[cfg_attr(feature = "test-source", allow(dead_code))]
mod live;
mod mcp;
mod receive;
mod receiving;
mod render;
pub mod source;
#[cfg(test)]
#[path = "../../tests/support/mod.rs"]
pub(crate) mod stub;

pub(crate) use install::{PLUGIN, write_plugin};
pub use install::{Scope, install, uninstall, write_files};
pub use mcp::serve;
pub(crate) use receiving::seed;

/// Who receives each agent's chats on this machine: each live lock.
pub fn receiving() -> Result<Vec<serde_json::Value>, crate::failure::Failure> {
    receiving::holders(&home())
}

/// plow's own folder: `$PLOW_HOME`, else `~/.plow`.
pub(crate) fn home() -> std::path::PathBuf {
    match std::env::var_os("PLOW_HOME").filter(|home| !home.is_empty()) {
        Some(home) => home.into(),
        None => std::env::home_dir().expect("a home folder").join(".plow"),
    }
}
