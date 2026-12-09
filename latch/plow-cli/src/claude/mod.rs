//! Plow chat in Claude Code.
//!
//! `plow install claude` registers `plow mcp claude` as the MCP server
//! `plow` and installs plow's plugin. Claude Code starts one server per
//! session.
//!
//! In each folder, the first session's server takes the folder's lock and
//! receives every chat of the agent (see `receiving`). It offers each
//! inbound message, one at a time, to the plugin's module
//! (`claude/plow/hooks/deliver.ts`), which takes it through the internal
//! `inbox` tool, submits it as the plugin's prompt and acknowledges it once
//! the prompt's turn starts. A chat's cursor moves only on that
//! acknowledgement.
//!
//! Every session's module also asks its server, through the internal
//! `latch_env` tool, for what makes the session's `latch` this machine's
//! agent, and sets it in the session's environment (see `latch_env`).

mod inbox;
mod install;
mod latch_env;
#[cfg_attr(feature = "test-source", allow(dead_code))]
mod live;
mod mcp;
mod receive;
mod receiving;
mod render;
pub mod source;
mod start;
#[cfg(test)]
#[path = "../../tests/support/mod.rs"]
mod stub;

pub use install::{Scope, install, uninstall};
pub use mcp::serve;
pub use start::start;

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
