//! Plow chat in Claude Code.
//!
//! `plow install claude` installs plow's plugin, whose manifest declares
//! `plow mcp claude` as its MCP server. Claude Code starts one server per
//! session.
//!
//! In each folder, the first session's server takes the folder's lock and
//! receives every chat of the agent (see `receiving`). It offers each
//! inbound message, one at a time, to the plugin's module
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
mod stub;

pub(crate) use install::write_plugin;
pub use install::{Scope, install, uninstall, write_files};
pub use mcp::serve;
pub(crate) use receiving::mark_new;

/// Who receives each agent's chats on this machine: each live lock.
pub fn receiving() -> Result<Vec<serde_json::Value>, crate::failure::Failure> {
    receiving::holders(&home())
}

/// Replaces `path` with `bytes` whole: a reader finds the old file or the
/// new one, never part of either.
pub(crate) fn replace_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().expect("a file in a folder"))?;
    staged.write_all(bytes)?;
    staged.persist(path).map(drop).map_err(|e| e.error)
}

/// plow's own folder: `$PLOW_HOME`, else `~/.plow`.
pub(crate) fn home() -> std::path::PathBuf {
    match std::env::var_os("PLOW_HOME").filter(|home| !home.is_empty()) {
        Some(home) => home.into(),
        None => std::env::home_dir().expect("a home folder").join(".plow"),
    }
}
