//! Plow chat in Claude Code.
//!
//! `plow install claude` registers `plow mcp claude` as the MCP server
//! `plow` and installs plow's plugin. Claude Code starts one server per
//! session, so the server is the session.
//!
//! A session receives nothing until its model calls `join` for a chat.
//! From then on each new message of that chat is offered, one at a time, to
//! the plugin's module (`claude/plow/hooks/deliver.ts`), which takes it
//! through the internal `inbox` tool, submits it as the plugin's prompt and
//! acknowledges it once the prompt's turn starts. A chat's cursor moves only
//! on that acknowledgement. The chats a session joined and their cursors are
//! kept under its `CLAUDE_CODE_SESSION_ID`, so `claude --resume` keeps them.

mod inbox;
mod install;
mod mcp;
mod receive;
mod render;
mod sessions;
pub mod source;

pub use install::{Scope, install, uninstall};
pub use mcp::serve;

/// plow's own folder: `$PLOW_HOME`, else `~/.plow`.
fn home() -> std::path::PathBuf {
    match std::env::var_os("PLOW_HOME").filter(|home| !home.is_empty()) {
        Some(home) => home.into(),
        None => std::env::home_dir().expect("a home folder").join(".plow"),
    }
}
