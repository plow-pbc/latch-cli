//! The command line: each command is a plain struct, and these definitions
//! are also the inputs `plow help --json` lists.

use std::path::PathBuf;
use std::sync::OnceLock;

use clap::{Args, Parser, Subcommand};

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
    /// Internal: on a Mac, install.sh's check that FILE is signed, by
    /// FILE.minisig, with the release key it carries, as plow release TAG
    #[command(hide = true)]
    VerifySignature(VerifyArgs),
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
pub struct VerifyArgs {
    /// The minisign public key: the base64 line of its key file
    #[arg(long)]
    pub key: String,
    /// The release FILE must be signed for: its trusted comment is `plow TAG`
    #[arg(long)]
    pub tag: String,
    pub file: PathBuf,
}
