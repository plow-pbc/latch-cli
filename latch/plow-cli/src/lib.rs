//! `plow`: Plow's command line for agents, and the Plow chat client it is
//! built on. Every command answers in JSON on stdout and fails with one JSON
//! error line on stderr; help text is the one exception.
//!
//! The client: [`auth`] finds the agent's credential, [`api::Client`] reads,
//! sends and starts chats with it, and [`listen::listen`] receives them.

pub mod api;
pub mod auth;
pub mod background;
mod chat;
mod claude;
mod cli;
pub mod failure;
mod help;
pub mod listen;
// latch's Plow logo, which `plow setup` opens with.
#[allow(dead_code)]
#[path = "../../src/logo.rs"]
mod logo;
pub mod new_agent;
mod output;
pub mod owner_login;
#[allow(dead_code)]
#[path = "../../src/paint.rs"]
mod paint;
mod progress;
mod setup;
mod signature;

use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};

use cli::{Cli, Command, InstallTool, Server, Tool};
use failure::{Failure, USAGE};

/// Runs the command line this process was given.
pub fn run() -> ExitCode {
    let matches = match Cli::command().try_get_matches() {
        Ok(matches) => matches,
        Err(err) => return usage_error(err),
    };
    let cli = Cli::from_arg_matches(&matches).expect("the command line was validated");
    let result = match cli.command {
        Command::Help(args) => help::run(&args, cli.pretty),
        Command::Chat(command) => tokio::runtime::Runtime::new()
            .expect("the runtime starts")
            .block_on(chat::run(command, cli.pretty)),
        Command::Setup(args) => return setup::main(&args),
        Command::Status => claude::receiving().map(|receiving| {
            let status = serde_json::json!({"version": cli::version(), "receiving": receiving});
            output::print_json(&status, cli.pretty)
        }),
        Command::Install(InstallTool::Claude(args)) => {
            match (args.files_only, args.new_agent_folder) {
                (true, Some(folder)) => new_agent::prepare(&folder, args.check),
                (true, None) => claude::write_files(),
                (false, _) => claude::install(args.scope.scope),
            }
            .map(|done| output::print_json(&done, cli.pretty))
        }
        Command::Uninstall(Tool::Claude(args)) => {
            claude::uninstall(args.scope).map(|done| output::print_json(&done, cli.pretty))
        }
        Command::Mcp(Server::Claude) => claude::serve(),
        Command::VerifySignature(args) => signature::run(&args, cli.pretty),
        Command::CheckLatch { dir, team: true } => background::checked_team_home(&dir).map(drop),
        Command::CheckLatch { dir, .. } => background::check_latch(&dir),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failure.report(),
    }
}

/// clap prints `--help` itself; `--version` is JSON, and every other parse
/// error is a usage failure.
fn usage_error(err: clap::Error) -> ExitCode {
    match err.kind() {
        ErrorKind::DisplayHelp => {
            output::print_text(&err.render().to_string());
            ExitCode::SUCCESS
        }
        ErrorKind::DisplayVersion => {
            // clap stops at `--version`, so `--pretty` is looked for by hand.
            let pretty = std::env::args().any(|word| word == "--pretty");
            output::print_json(&serde_json::json!({ "version": cli::version() }), pretty);
            ExitCode::SUCCESS
        }
        // A bare `plow`: clap's error would be the whole help text.
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            let message = "plow needs a command".to_string();
            Failure::new(USAGE, message)
                .next("plow help --json")
                .report()
        }
        _ => Failure::new(USAGE, err.to_string().trim_end().to_string())
            .next("plow help")
            .report(),
    }
}

/// Replaces `path` with `bytes` whole: a reader finds the old file or the
/// new one, never part of either.
fn replace_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let staged = stage(path, bytes)?;
    staged.persist(path).map(drop).map_err(|e| e.error)
}

/// `bytes` in a new file beside `path`, ready to replace it.
fn stage(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().expect("a file in a folder"))?;
    staged.write_all(bytes)?;
    Ok(staged)
}

/// `text` as the whole of `path`, in a folder made if missing, as
/// `replace_file` writes it.
fn write_file(path: &std::path::Path, text: &str) -> Result<(), Failure> {
    let written = std::fs::create_dir_all(path.parent().expect("each file is in a folder"))
        .and_then(|()| replace_file(path, text.as_bytes()));
    written.map_err(|e| cant_write(path, e))
}

fn cant_write(path: &std::path::Path, e: impl ToString) -> Failure {
    Failure::new(failure::FAILED, format!("Can't write {}.", path.display()))
        .detail("cause", e.to_string())
}

/// Syncs `dir` and every folder above it, so the entries made in them
/// survive a power loss.
fn sync_dirs(dir: &std::path::Path) -> std::io::Result<()> {
    for dir in std::path::absolute(dir)?.ancestors() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_relative_folder_is_synced_up_to_the_root() {
        // The test runs in the crate's folder, where `src` is.
        super::sync_dirs(std::path::Path::new("src")).unwrap();
    }
}
