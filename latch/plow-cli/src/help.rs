//! `plow help`: a command's `--help` text, or with `--json` every command
//! for a program. The parser in `cli.rs` gives each command's inputs and
//! text; `ENTRIES` holds what it does not (output, side effects, retry,
//! examples), one per command, and the tests fail when the two part ways.

use clap::{ArgAction, CommandFactory};
use serde::Serialize;

use crate::cli::{Cli, HelpArgs};
use crate::failure::{CODES, EXITS, Failure, USAGE};
use crate::output;

/// What plow knows about a command beyond what its parser says.
struct Entry {
    /// The command's words joined by `.`: its stable action id.
    id: &'static str,
    /// What it prints on success.
    output: &'static str,
    /// What running it changes; none for a command that changes nothing.
    side_effects: Option<&'static str>,
    retry: &'static str,
    examples: &'static [Example],
}

struct Example {
    what: &'static str,
    /// The words after `plow`.
    args: &'static [&'static str],
}

const ENTRIES: &[Entry] = &[
    Entry {
        id: "help",
        output: "A command's --help text; with --json, `version`, `exit_codes`, `error_codes` and `actions`, one per command.",
        side_effects: None,
        retry: "Changes nothing: resend it any time.",
        examples: &[
            Example {
                what: "Every command, for a program",
                args: &["help", "--json"],
            },
            Example {
                what: "One command's help",
                args: &["help", "help"],
            },
        ],
    },
    Entry {
        id: "chat.list",
        output: "`chats`: each with its `uid`, `display_name` (null when it has none) and `participants`, as Plow has them.",
        side_effects: None,
        retry: "Changes nothing: resend it any time.",
        examples: &[Example {
            what: "This agent's chats",
            args: &["chat", "list"],
        }],
    },
    Entry {
        id: "chat.read",
        output: "`chat_uid`, `messages` newest first (each `uid`, `chat_uid`, `direction`, `body`, `sender`, `created_at`, `status`, `attachments`), and `next_before`: the `--before` for the next older page, null at the start.",
        side_effects: None,
        retry: "Changes nothing: resend it any time.",
        examples: &[
            Example {
                what: "The newest ten messages",
                args: &["chat", "read", "cht_x", "--limit", "10"],
            },
            Example {
                what: "The page before that",
                args: &["chat", "read", "cht_x", "--before", "msg_y"],
            },
        ],
    },
    Entry {
        id: "chat.send",
        output: "`message`: the message as Plow recorded it, outbound from the agent's line.",
        side_effects: Some("Texts everyone in the chat."),
        retry: "Once only. After `outcome_unknown`, read the chat before resending; `repeat` means Plow held a copy of the agent's last message and will never deliver it.",
        examples: &[Example {
            what: "Send what stdin holds",
            args: &["chat", "send", "cht_x", "-"],
        }],
    },
    Entry {
        id: "chat.create",
        output: "`chat` (its `uid`, `display_name` and `participants`, as Plow has them) and `created`: false when these people already had a chat on this line and the text went there.",
        side_effects: Some(
            "Texts every member; the receiving session gets the new chat like any other.",
        ),
        retry: "After `outcome_unknown`, resend with the same --idempotency-key: Plow cannot text twice for one key.",
        examples: &[Example {
            what: "A group with two people",
            args: &[
                "chat",
                "create",
                "Hello both",
                "--member",
                "+15550100",
                "--member",
                "sam@example.com",
                "--idempotency-key",
                "intro-1",
            ],
        }],
    },
];

pub fn run(args: &HelpArgs, pretty: bool) -> Result<(), Failure> {
    let mut root = Cli::command();
    root.build();
    let command = find(&root, &args.path).ok_or_else(|| {
        let message = format!("no command `plow {}`", args.path.join(" "));
        Failure::new(USAGE, message).next("plow help --json")
    })?;
    if !args.json {
        output::print_text(&command.clone().render_long_help().to_string());
        return Ok(());
    }
    let mut actions = Vec::new();
    collect(command, &args.path, &mut actions);
    let help = Help {
        version: crate::cli::version(),
        exit_codes: (EXITS.iter())
            .map(|&(code, meaning)| ExitCodeHelp { code, meaning })
            .collect(),
        error_codes: (CODES.iter())
            .map(|code| ErrorCodeHelp {
                code: code.name,
                exit: code.exit,
            })
            .collect(),
        actions: (actions.iter())
            .map(|(id, command)| describe(id, command))
            .collect(),
    };
    output::print_json(&help, pretty);
    Ok(())
}

#[derive(Serialize)]
struct Help {
    version: &'static str,
    exit_codes: Vec<ExitCodeHelp>,
    error_codes: Vec<ErrorCodeHelp>,
    actions: Vec<Action>,
}

#[derive(Serialize)]
struct ExitCodeHelp {
    code: u8,
    meaning: &'static str,
}

#[derive(Serialize)]
struct ErrorCodeHelp {
    code: &'static str,
    exit: u8,
}

#[derive(Serialize)]
struct Action {
    id: String,
    usage: String,
    /// The first line of `about`, as `plow --help` lists the command.
    summary: String,
    about: String,
    inputs: Vec<Input>,
    output: &'static str,
    side_effects: Option<&'static str>,
    retry: &'static str,
    examples: Vec<ExampleHelp>,
}

#[derive(Serialize)]
struct Input {
    name: String,
    /// `--long`; none for a positional input.
    flag: Option<String>,
    required: bool,
    repeatable: bool,
    /// What it takes (`COMMAND`), none for a switch.
    value: Option<String>,
    about: String,
}

#[derive(Serialize)]
struct ExampleHelp {
    what: &'static str,
    command: String,
}

/// The command `path` names, from the root.
fn find<'a>(root: &'a clap::Command, path: &[String]) -> Option<&'a clap::Command> {
    path.iter()
        .try_fold(root, |command, word| command.find_subcommand(word))
}

/// Every command under `command` (itself included) that runs, with its id.
fn collect<'a>(
    command: &'a clap::Command,
    path: &[String],
    out: &mut Vec<(String, &'a clap::Command)>,
) {
    if !command.is_subcommand_required_set() {
        out.push((path.join("."), command));
    }
    for sub in command.get_subcommands() {
        let mut path = path.to_vec();
        path.push(sub.get_name().to_string());
        collect(sub, &path, out);
    }
}

fn describe(id: &str, command: &clap::Command) -> Action {
    let entry = (ENTRIES.iter())
        .find(|entry| entry.id == id)
        .unwrap_or_else(|| panic!("no help entry for `{id}`"));
    let about = command.get_long_about().or(command.get_about());
    Action {
        id: id.to_string(),
        usage: (command.clone().render_usage().to_string())
            .trim_start_matches("Usage: ")
            .to_string(),
        summary: command
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default(),
        about: about.map(ToString::to_string).unwrap_or_default(),
        inputs: inputs(command),
        output: entry.output,
        side_effects: entry.side_effects,
        retry: entry.retry,
        examples: (entry.examples.iter())
            .map(|example| ExampleHelp {
                what: example.what,
                command: format!("plow {}", example.args.join(" ")),
            })
            .collect(),
    }
}

fn inputs(command: &clap::Command) -> Vec<Input> {
    (command.get_arguments())
        .filter(|arg| !matches!(arg.get_action(), ArgAction::Help | ArgAction::Version))
        .map(|arg| {
            let takes_value = arg.get_action().takes_values();
            let value = takes_value.then(|| match arg.get_value_names() {
                Some(names) => names
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" "),
                None => arg.get_id().as_str().to_uppercase(),
            });
            Input {
                name: arg.get_id().to_string(),
                flag: arg.get_long().map(|long| format!("--{long}")),
                required: arg.is_required_set(),
                repeatable: matches!(arg.get_action(), ArgAction::Append),
                value,
                about: arg.get_help().map(ToString::to_string).unwrap_or_default(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runnable() -> Vec<String> {
        let mut root = Cli::command();
        root.build();
        let mut out = Vec::new();
        collect(&root, &[], &mut out);
        out.into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn the_parser_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_command_has_one_entry_and_every_entry_a_command() {
        let mut ids: Vec<&str> = ENTRIES.iter().map(|entry| entry.id).collect();
        ids.sort();
        let mut commands = runnable();
        commands.sort();
        assert_eq!(ids, commands);
    }

    #[test]
    fn every_example_runs_the_command_it_is_listed_under() {
        for entry in ENTRIES {
            for example in entry.examples {
                let words = std::iter::once("plow").chain(example.args.iter().copied());
                let mut matches = Cli::command()
                    .try_get_matches_from(words)
                    .unwrap_or_else(|err| panic!("`{}`: {err}", example.args.join(" ")));
                let mut ran = Vec::new();
                while let Some((name, sub)) = matches.remove_subcommand() {
                    ran.push(name);
                    matches = sub;
                }
                assert_eq!(ran.join("."), entry.id, "`{}`", example.args.join(" "));
            }
        }
    }
}
