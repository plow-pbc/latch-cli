//! The command line: each command is a plain struct, and these definitions
//! are also the inputs `plow help --json` lists.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;

use clap::{Args, Parser, Subcommand};

use crate::claude::Scope;

/// What `--version` prints (as `{"version": …}`): `0.1.0 (commit 1a2b3c4d5)`.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        format!(
            "{} (commit {})",
            env!("CARGO_PKG_VERSION"),
            env!("PLOW_COMMIT")
        )
    })
}

#[derive(Parser, Debug)]
#[command(
    name = "plow",
    version = version(),
    about = "Plow for agents. Every command answers in JSON; `plow help --json` describes them all.",
    disable_help_subcommand = true,
    subcommand_required = true
)]
pub struct Cli {
    /// Indent the JSON a command prints, for a person to read; the same
    /// content either way
    #[arg(long, global = true)]
    pub pretty: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Describe plow's commands: a command's --help, or with --json every command for a program
    Help(HelpArgs),
    /// Start Claude Code as this machine's Plow agent, in a folder it trusts, with plow's plugin installed
    Claude(ClaudeArgs),
    /// Say which Claude Code session receives each agent's chats, by its folder
    Status,
    /// Add plow to an agent tool
    #[command(subcommand, subcommand_required = true)]
    Install(Tool),
    /// Take plow out of an agent tool
    #[command(subcommand, subcommand_required = true)]
    Uninstall(Tool),
    /// The MCP server an agent tool starts; not run by hand
    #[command(subcommand, subcommand_required = true)]
    Mcp(Server),
}

#[derive(Args, Debug)]
pub struct ClaudeArgs {
    /// The folder Claude Code works in, made if missing; ~/plow if none
    #[arg(value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Arguments for `claude` itself, after `--`
    #[arg(last = true, value_name = "CLAUDE_ARGS")]
    pub args: Vec<OsString>,
}

#[derive(Subcommand, Debug)]
pub enum Tool {
    /// Claude Code: plow's MCP server, and the plugin that hands one session the agent's chat messages
    Claude(ScopeArgs),
}

#[derive(Args, Debug)]
pub struct ScopeArgs {
    /// Claude Code's config scope: user for every folder, local or project for this one
    #[arg(long, value_enum, default_value_t = Scope::User)]
    pub scope: Scope,
}

#[derive(Subcommand, Debug)]
pub enum Server {
    /// Serve a Claude Code session plow's chat tools over MCP on stdio
    Claude,
}

#[derive(Args, Debug)]
pub struct HelpArgs {
    /// The command to describe, by its words; none for plow itself
    #[arg(value_name = "COMMAND")]
    pub path: Vec<String>,

    /// Describe the command and every command under it as JSON
    #[arg(long)]
    pub json: bool,
}
