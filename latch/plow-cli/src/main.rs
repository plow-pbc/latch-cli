//! `plow`: Plow's command line for agents. Every command answers in JSON on
//! stdout and fails with one JSON error line on stderr; help text is the one
//! exception.

mod claude;
mod cli;
mod failure;
mod help;
mod output;

use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};

use cli::{Cli, Command, Server, Tool};
use failure::{Failure, USAGE};

fn main() -> ExitCode {
    let matches = match Cli::command().try_get_matches() {
        Ok(matches) => matches,
        Err(err) => return usage_error(err),
    };
    let cli = Cli::from_arg_matches(&matches).expect("the command line was validated");
    let result = match cli.command {
        Command::Help(args) => help::run(&args, cli.pretty),
        Command::Claude(args) => Err(claude::start(args.dir, args.args)),
        Command::Status => claude::receiving().map(|receiving| {
            let status = serde_json::json!({"version": cli::version(), "receiving": receiving});
            output::print_json(&status, cli.pretty)
        }),
        Command::Install(Tool::Claude(args)) => {
            claude::install(args.scope).map(|done| output::print_json(&done, cli.pretty))
        }
        Command::Uninstall(Tool::Claude(args)) => {
            claude::uninstall(args.scope).map(|done| output::print_json(&done, cli.pretty))
        }
        Command::Mcp(Server::Claude) => claude::serve(),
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
