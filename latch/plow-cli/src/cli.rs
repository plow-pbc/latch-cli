//! The command line: each command is a plain struct, and these definitions
//! are also the inputs `plow help --json` lists.

use std::path::PathBuf;
use std::sync::OnceLock;

use clap::{Args, Parser, Subcommand};

use crate::claude::Scope;

/// What `--version` prints (as `{"version": …}`), e.g. `0.1.0 (commit
/// 1a2b3c4d5, local build)`, or for a release build `0.1.0 (12): commit …,
/// standalone tag plow-v0.1.0-12`. The plow release workflow sets
/// `LATCH_BUILD_NUMBER` (its run number) and `LATCH_BUILD_CHANNEL`, as
/// latch's release does for latch.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let about = format!(
            "commit {}, {}",
            env!("PLOW_COMMIT"),
            option_env!("LATCH_BUILD_CHANNEL").unwrap_or("local build"),
        );
        version_line(
            env!("CARGO_PKG_VERSION"),
            option_env!("LATCH_BUILD_NUMBER"),
            &about,
        )
    })
}

fn version_line(package: &str, number: Option<&str>, about: &str) -> String {
    match number {
        Some(number) => format!("{package} ({number}): {about}"),
        None => format!("{package} ({about})"),
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "plow",
    version = version(),
    about = "Plow for agents. Run `plow help --json` for command details.",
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
    /// Plow chat as this machine's agent: list its chats, read one, send to one, save a file from one, react to a message
    #[command(subcommand)]
    Chat(ChatCommand),
    /// On a Mac, at a terminal: install what a Plow agent runs on, sign in, make your agent and start it in the background; safe to run again
    ///
    /// Once you've named your agent and picked its number, setup shows what happens next and waits: press Enter there (anything else stops setup before your agent is made) and it makes the agent, starts it in the background and opens it in this terminal, in its folder. Close the tab or window whenever you like, or press Ctrl-b then d to step out: the agent keeps running, and `kitchen attach sous` in its folder opens it again.
    ///
    /// The agent runs under your macOS account, with its permissions. Its latch commands use its agent identity. Its session can also reach this Mac's latch host as you, through your local connection, where your device rule governs judged requests.
    ///
    /// Each flag answers one of setup's questions ahead; it asks the rest.
    Setup(SetupArgs),
    /// Say which Claude Code session receives each agent's chats, by its folder
    Status,
    /// Add plow to an agent tool
    #[command(subcommand, subcommand_required = true)]
    Install(InstallTool),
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
    /// Internal: check that the latch folders in DIR, a PLOW_HOME, are plow's own: the plugin's check before a session's first Bash command. With --team, DIR is a team's folder, whose .plow can't be a link either: the Mac app's check before Start
    #[command(hide = true)]
    CheckLatch {
        dir: PathBuf,
        #[arg(long)]
        team: bool,
    },
}

#[derive(Args, Debug, Default)]
pub struct SetupArgs {
    /// The agent's name, shown on its contact card and in every chat
    #[arg(long, allow_hyphen_values = true, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub name: Option<String>,
    /// The agent's folder, made if missing, instead of ~/Plow/agents/NAME; without --name, the agent is named after it. Setup doesn't ask before using one that exists, but leaves trusting it to Claude Code, and refuses one set up with another name or line than the flags give
    #[arg(long, value_name = "DIR", value_parser = absolute)]
    pub folder: Option<PathBuf>,
    /// The agent's phone line: its uid or number, as `latch agents lines` lists them. If it's not free, setup lists the free ones and asks
    #[arg(long, conflicts_with = "no_line")]
    pub line: Option<String>,
    /// A team without an agent: no phone line and no Plow sign-in, so latch's host isn't started. A folder that has an agent, or an unfinished one, is refused. The Plow app can give the team a line later
    #[arg(long)]
    pub no_line: bool,
    /// Yes to installing what's missing, to using a folder that exists and to starting; not to trusting the folder
    #[arg(long)]
    pub yes: bool,
    /// Don't update latch or kitchen, and don't start latch's host; what's missing is still installed
    #[arg(long)]
    pub tools_as_is: bool,
    /// The state folder of the latch login to set up with, instead of latch's own default
    #[arg(long, value_name = "PATH", hide = true, value_parser = absolute)]
    pub latch_state_dir: Option<PathBuf>,
    /// Where agents' credentials are kept, instead of ~/Library/Application Support/Plow/agents
    #[arg(long, value_name = "PATH", hide = true, value_parser = absolute)]
    pub credentials_dir: Option<PathBuf>,
}

fn absolute(path: &str) -> std::io::Result<PathBuf> {
    std::path::absolute(path)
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

#[derive(Subcommand, Debug)]
pub enum Tool {
    /// Claude Code: plow's MCP server, and the plugin that hands one session the agent's chat messages
    Claude(ScopeArgs),
}

#[derive(Subcommand, Debug)]
pub enum InstallTool {
    /// Claude Code: plow's plugin, which brings plow's MCP server and hands one session the agent's chat messages
    Claude(InstallArgs),
}

#[derive(Args, Debug)]
pub struct InstallArgs {
    #[command(flatten)]
    pub scope: ScopeArgs,
    /// Only write the plugin's files and say where, for a harness to load with --plugin-dir; Claude Code's config is left alone, but for the first-run questions --new-agent-folder answers
    #[arg(long, conflicts_with = "scope")]
    pub files_only: bool,
    /// With --files-only: the folder of an agent just made there, its credential in the folder's .plow: writes the plugin in that .plow and the folder's .kitchen.json, as plow setup does, and its first session there receives what was said to it since it was made. Without a credential in .plow (a team without a line), plow writes .kitchen.json and skips the plugin: the lead and cooks run without the plow plugin and share signed-out latch state in .plow/cooks/latch. With or without a line, plow marks onboarding complete in Claude Code's .claude.json and sets the text style to dark if unset; whether to trust the folder is left to Claude Code
    #[arg(long, requires = "files_only", conflicts_with = "scope")]
    pub new_agent_folder: Option<PathBuf>,
    /// With --new-agent-folder, before the agent is made: write nothing; confirm this plow supports --new-agent-folder, and refuse a plow setup unfinished in the folder
    #[arg(long, requires = "new_agent_folder", conflicts_with = "scope")]
    pub check: bool,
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
    /// Send one message to a chat as the agent, files too, with one attempt
    Send(SendArgs),
    /// Start a chat on the agent's line by texting its members; Plow adds the owner
    Create(CreateArgs),
    /// Save a file sent in a chat, by its attachment's uid
    Download(DownloadArgs),
    /// Put an emoji on a message as the agent, or take the agent's off
    React(ReactArgs),
}

#[derive(Args, Debug)]
pub struct DownloadArgs {
    /// The chat's uid (`cht_…`)
    #[arg(value_name = "CHAT")]
    pub chat: String,

    /// The attachment's uid (`att_…`), from a message's `attachments`
    #[arg(value_name = "ATTACHMENT")]
    pub attachment: String,

    /// The folder to save it in, made if missing; $PLOW_HOME/files (default ~/.plow/files) if none
    #[arg(long, value_name = "DIR")]
    pub to: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct ReactArgs {
    /// The chat's uid (`cht_…`)
    #[arg(value_name = "CHAT")]
    pub chat: String,

    /// The message's uid (`msg_…`)
    #[arg(value_name = "MESSAGE")]
    pub message: String,

    /// The emoji to put on it, replacing the agent's own reaction there
    #[arg(long, value_name = "EMOJI", required_unless_present = "remove")]
    pub emoji: Option<String>,

    /// Take the agent's reaction off the message instead
    #[arg(long, conflicts_with = "emoji")]
    pub remove: bool,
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

    /// What to send; `-` reads it from stdin. May be left out with --file
    #[arg(value_name = "TEXT", required_unless_present = "files")]
    pub text: Option<String>,

    /// Check for newer inbound messages after this ID. If found, return sent=false and newer instead of sending
    #[arg(long, value_name = "MESSAGE")]
    pub read_through: Option<String>,

    /// A file to send with it, up to four: a photo, video, audio or document
    #[arg(long = "file", value_name = "PATH")]
    pub files: Vec<PathBuf>,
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

    /// Sets the chat's trusted setting in Plow
    #[arg(long)]
    pub trusted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_numbered_build_shows_its_number_after_the_version() {
        assert_eq!(
            version_line(
                "0.1.0",
                Some("12"),
                "commit abc, standalone tag plow-v0.1.0-12"
            ),
            "0.1.0 (12): commit abc, standalone tag plow-v0.1.0-12"
        );
    }
}
