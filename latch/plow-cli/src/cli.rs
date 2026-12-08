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
    /// Plow chat as this machine's agent: list its chats, read one, send to one
    #[command(subcommand)]
    Chat(ChatCommand),
    /// The owner's contact book in Plow: who each handle is, and what the owner calls them
    #[command(subcommand)]
    Contacts(ContactsCommand),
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
    /// Internal: on a Mac, install.sh's check that FILE is signed, by
    /// FILE.minisig, with the release key it carries, as plow release TAG
    #[command(hide = true)]
    VerifySignature(VerifyArgs),
}

#[derive(Args, Debug)]
pub struct VerifyArgs {
    /// The minisign public key: the base64 line of its key file
    #[arg(long)]
    pub key: String,
    /// The release FILE must be signed for: its trusted comment is `plow TAG`
    #[arg(long)]
    pub tag: String,
    pub file: PathBuf,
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

#[derive(Subcommand, Debug)]
pub enum ChatCommand {
    /// List the chats this agent can use
    List,
    /// Read one page of a chat, newest first
    Read(ReadArgs),
    /// Send one message to a chat as the agent, with one attempt
    Send(SendArgs),
    /// Start a chat on the agent's line by texting its members; Plow adds the owner
    Create(CreateArgs),
}

#[derive(Args, Debug)]
pub struct ReadArgs {
    /// The chat's uid (`cht_…`)
    #[arg(value_name = "CHAT")]
    pub chat: String,

    /// How many messages, from 1 to 100
    #[arg(long, value_name = "N", default_value_t = 20, value_parser = clap::value_parser!(u8).range(1..=100))]
    pub limit: u8,

    /// Read the messages older than this one: a page's `next_before`
    #[arg(long, value_name = "MESSAGE")]
    pub before: Option<String>,
}

#[derive(Args, Debug)]
pub struct SendArgs {
    /// The chat's uid (`cht_…`)
    #[arg(value_name = "CHAT")]
    pub chat: String,

    /// What to send; `-` reads it from stdin
    #[arg(value_name = "TEXT")]
    pub text: String,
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

#[derive(Args, Debug)]
pub struct CreateArgs {
    /// The first message; `-` reads it from stdin
    #[arg(value_name = "TEXT")]
    pub text: String,

    /// Someone to text: an E.164 number or an iMessage email; once per person
    #[arg(long = "member", value_name = "HANDLE", required = true)]
    pub members: Vec<String>,

    /// Names this start: resent with the same key, it reaches the same chat without a second text
    #[arg(long, value_name = "KEY")]
    pub idempotency_key: String,

    /// Give every member the agent's full trust in this chat
    #[arg(long)]
    pub trusted: bool,
}

#[derive(Subcommand, Debug)]
pub enum ContactsCommand {
    /// List the contact book: the owner first, then everyone named in it
    List,
    /// Record a person's name, or who they are to the owner
    Set(ContactSetArgs),
}

#[derive(Args, Debug)]
pub struct ContactSetArgs {
    /// Their handle: an E.164 number or an iMessage email
    #[arg(value_name = "HANDLE")]
    pub handle: String,

    /// What the owner calls them; "" clears it
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Who they are to the owner, such as "sister" or "landlord"; "" clears it
    #[arg(long, value_name = "RELATIONSHIP")]
    pub relationship: Option<String>,
}
