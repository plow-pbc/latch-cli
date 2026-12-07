//! Plow chat in Claude Code.
//!
//! `plow install claude` registers `plow mcp claude` as the MCP server
//! `plow` and installs plow's plugin. Claude Code starts one server per
//! session.
//!
//! One session receives an agent's chats: the one whose model called
//! `start_receiving`, named by the session id its plugin's hook runs in
//! (the server's own environment can be stale after a resume). Its server
//! offers each inbound message, one at a time, to the plugin's module
//! (`claude/plow/hooks/deliver.ts`), which takes it through the internal
//! `inbox` tool, submits it as the plugin's prompt and acknowledges it once
//! the prompt's turn starts. A chat's cursor moves only on that
//! acknowledgement. See `receiving` for who holds the claim and how
//! `claude --resume` takes it back.

mod inbox;
mod install;
mod mcp;
mod receive;
mod receiving;
mod render;
pub mod source;

pub use install::{Scope, install, uninstall};
pub use mcp::serve;

/// Who receives each agent's chats on this machine.
pub fn receiving() -> Result<Vec<serde_json::Value>, crate::failure::Failure> {
    receiving::claims(&home())
}

/// plow's own folder: `$PLOW_HOME`, else `~/.plow`.
fn home() -> std::path::PathBuf {
    match std::env::var_os("PLOW_HOME").filter(|home| !home.is_empty()) {
        Some(home) => home.into(),
        None => std::env::home_dir().expect("a home folder").join(".plow"),
    }
}
