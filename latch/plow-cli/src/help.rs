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
        output: "`chats`: each with its `uid`, `display_name` (null when it has none), `trusted` (the chat's trusted setting in Plow) and `participants`, as Plow has them.",
        side_effects: None,
        retry: "Changes nothing: resend it any time.",
        examples: &[Example {
            what: "This agent's chats",
            args: &["chat", "list"],
        }],
    },
    Entry {
        id: "chat.read",
        output: "`chat_uid`, `messages` newest first (each `uid`, `chat_uid`, `direction`, `body`, `sender`, `created_at`, `status`, `attachments`, `reactions`), and `next_before`: the `--before` for the next older page, null at the start.",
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
        output: "`message`: the message as Plow recorded it, outbound from the agent's line. With --read-through MESSAGE a stale reply returns `sent: false` and `newer` instead.",
        side_effects: Some(
            "Checks --read-through before uploads. Texts everyone in the chat. Each --file is uploaded to Plow first; when one fails, nothing is sent.",
        ),
        retry: "If refused, read `newer` (oldest first) and reconsider before retrying at most once with the last uid. After `outcome_unknown`, read the chat before resending; `repeat` means Plow held a copy of the agent's last message and will never deliver it.",
        examples: &[
            Example {
                what: "Send what stdin holds",
                args: &["chat", "send", "cht_x", "-"],
            },
            Example {
                what: "Send a photo with a caption",
                args: &["chat", "send", "cht_x", "The view", "--file", "view.jpg"],
            },
        ],
    },
    Entry {
        id: "chat.create",
        output: "`chat` (its `uid`, `display_name`, `trusted` and `participants`, as Plow has them) and `created`: false when these people already had a chat on this line and the text went there.",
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
    Entry {
        id: "chat.download",
        output: "`path` (where it was saved, as `<uid><ext>`, the extension of the sender's filename), `size_bytes`, `uid`, `message_uid`, `filename` and `content_type` (null when the sender's provider gave none).",
        side_effects: Some(
            "Writes the file in DIR, made if missing, replacing one of the same name.",
        ),
        retry: "Safe to resend: it saves the same file again. Plow keeps a file only as long as its provider does.",
        examples: &[
            Example {
                what: "Save a photo someone sent",
                args: &["chat", "download", "cht_x", "att_y"],
            },
            Example {
                what: "Into this folder",
                args: &["chat", "download", "cht_x", "att_y", "--to", "."],
            },
        ],
    },
    Entry {
        id: "chat.react",
        output: "`chat_uid`, `message_uid`, and `reactions`: every reaction on the message now, as Plow has them (each `type`, `custom_emoji` and `actor`).",
        side_effects: Some(
            "Shows the emoji on the message in the chat, replacing the agent's own reaction; --remove takes the agent's off.",
        ),
        retry: "Safe to resend: the agent has one reaction a message, and a resend sets the same one.",
        examples: &[
            Example {
                what: "Put 👀 on a message",
                args: &["chat", "react", "cht_x", "msg_y", "--emoji", "👀"],
            },
            Example {
                what: "Take the agent's reaction off",
                args: &["chat", "react", "cht_x", "msg_y", "--remove"],
            },
        ],
    },
    Entry {
        id: "setup",
        output: "On a Mac. Text for a person at a terminal, not JSON: the Plow logo, a line for each step, its questions, less those a flag answers (the agent's number, each shown with its persona's name; then the agent's name, that one by default and the name on its contact card), then a box saying what Enter does and how to open the agent again (`kitchen attach` in its folder). After Enter, or at once with --yes, it opens the agent in this terminal until the person leaves it, then prints that command again.",
        side_effects: Some(
            "Installs what is missing: tmux with Homebrew, and Claude Code, latch and kitchen with their own installers (into ~/.local/bin); latch's and kitchen's run only once their release's signed SHA256SUMS lists them. Updates latch and kitchen through `latch update` and `kitchen update`, which never install an older release; not with --tools-as-is. Runs Claude Code's own sign-in if it is signed out. Signs latch in to Plow as the owner by text, unless it is; plow never holds that login. When another Mac on the account has this one's name, asks whether to replace it (`latch login --replace`, which signs that one out of Plow) or to use another name. Only once the person presses Enter at the handoff (anything else stops setup), or with --yes: has latch make the agent on the chosen number, with a greeting text to the owner if the account has a phone number or Apple ID, its credential in a folder of its own in `~/Library/Application Support/Plow/agents`, which `.plow/agent.env` in the agent's folder (`~/Plow/agents/<slug>`, or --folder) links to. With --no-line it makes no agent and leaves Plow's sign-in alone. Writes that folder's `.plow/.gitignore`, so none of `.plow` is committed, its `.kitchen.json` and plow's plugin files. In Claude Code's user config (`.claude.json` in $CLAUDE_CONFIG_DIR, else home) it marks onboarding done, sets the default text style if none is chosen, and trusts the agent's folder if setup has just made it in ~/Plow/agents (Claude Code asks about any other, whatever the flags), so the agent's session meets fewer of Claude Code's first-run screens; any that remain are answered in the terminal setup attaches to the agent. It starts the agent there as kitchen's sous in the background, starts latch's host if it isn't running (not with --tools-as-is or --no-line), and attaches this terminal to the agent with `kitchen attach`. The agent runs under your macOS account, with its permissions. Its latch commands use its agent identity. Its session can also reach this Mac's latch host as you, through your local connection, where your device rule governs judged requests.",
        ),
        retry: "Safe to run again: it installs only what is missing, and updates only to a newer release or, for latch, reinstalls the same one to repair it. When an update stops a latch host running in a terminal, setup starts it again in the background with the flags it had. The same name keeps that agent and its credential, starting whatever stopped; a new name adds another agent. Nothing starts at login: after a restart, run it again.",
        examples: &[
            Example {
                what: "Set up this Mac",
                args: &["setup"],
            },
            Example {
                what: "An agent in a folder of your own, asking only what can't be a flag: Claude's and Plow's sign-ins",
                args: &[
                    "setup",
                    "--folder",
                    "code/robin",
                    "--name",
                    "Robin",
                    "--line",
                    "ln_x",
                    "--yes",
                ],
            },
        ],
    },
    Entry {
        id: "status",
        output: "`version`, and `receiving`: each Claude Code session's server that holds a folder's lock on this machine, as `folder`, `agent`, `api_base`, `pid` and `since`. That session receives every chat of the agent.",
        side_effects: None,
        retry: "Changes nothing: resend it any time.",
        examples: &[Example {
            what: "Who receives",
            args: &["status"],
        }],
    },
    Entry {
        id: "install.claude",
        output: "`target`, `scope`, `plugin` (the folder plow's plugin was written to), `restart_required` and `next`. With --files-only: `target`, `plugin_dir` (the plugin's own folder, for --plugin-dir) and `next`; with --new-agent-folder too: `target` and `folder`.",
        side_effects: Some(
            "Writes plow's Claude Code plugin under $PLOW_HOME/claude/plugin (default ~/.plow), and installs the plugin at the scope given, through the `claude` command. The plugin brings its MCP server, `plow mcp claude`, started by the name `plow` on the session's PATH with the session's environment, PLOW_HOME included. Running Claude Code sessions take it up once restarted. After plow is updated, `plow mcp claude` brings the plugin under its PLOW_HOME up to date for the next session; where that isn't the install's PLOW_HOME, rerun `plow install claude` from the original folder with the original scope and PLOW_HOME, or, for a plugin written with --files-only, `plow install claude --files-only` with its PLOW_HOME. Updating a Mac from a plow whose plugin didn't set up latch as the agent: rerun `plow install claude` with the original scope and PLOW_HOME before starting or resuming a session, so no session runs the old plugin. Upgrading from an install that registered `plow` as an MCP server of its own: rerun `plow install claude` once, at its original scope, before restarting; until then a session runs two plow servers. That install's PLOW_HOME is not kept: start the session with it, or the server uses ~/.plow and its agent. Several agents on one machine: give each agent's session its own PLOW_HOME (for example through your harness). With --files-only it only writes the plugin and leaves Claude Code's settings unchanged, but for the first-run questions --new-agent-folder answers: start Claude Code with --plugin-dir and plugin_dir, plow on its PATH, and this PLOW_HOME, if set, as an absolute path. With --new-agent-folder, for an agent just made in that folder with its credential in the folder's .plow: writes the plugin under that .plow, whatever PLOW_HOME is, and the folder's .kitchen.json as plow setup does (keeping the file's other settings), and the agent's first session there receives what was said to it since it was made. Without a credential in .plow (a team without a line), plow writes .kitchen.json and skips the plugin: the lead and cooks run without the plow plugin and share signed-out latch state in .plow/cooks/latch. With or without a line, plow marks onboarding complete in Claude Code's .claude.json and sets the text style to dark if unset; whether to trust the folder is left to Claude Code. If that file can't be changed, Claude Code asks those questions too. A .kitchen.json that isn't a JSON object is refused, never replaced. With --check too, before the agent is made, it writes nothing: it confirms support for --new-agent-folder and refuses a plow setup unfinished in the folder.",
        ),
        retry: "Safe to run again: it replaces what an earlier install registered.",
        examples: &[
            Example {
                what: "For every folder",
                args: &["install", "claude"],
            },
            Example {
                what: "For this folder only",
                args: &["install", "claude", "--scope", "local"],
            },
            Example {
                what: "Only write the plugin, for a harness's --plugin-dir",
                args: &["install", "claude", "--files-only"],
            },
        ],
    },
    Entry {
        id: "uninstall.claude",
        output: "`target`, `scope`, `restart_required` and `next`.",
        side_effects: Some(
            "Removes plow's MCP server, plugin and plugin marketplace from Claude Code at the scope given. Nothing there is fine.",
        ),
        retry: "Safe to run again.",
        examples: &[Example {
            what: "From every folder",
            args: &["uninstall", "claude"],
        }],
    },
    Entry {
        id: "mcp.claude",
        output: "MCP (JSON-RPC 2.0, one message a line) on stdout, and nothing else. Tools: `list_chats`, `read_chat`, `send_message`, `create_chat`, `get_attachment`, `typing` and `react`. The plugin uses `inbox` internally. `send_message` takes optional `read_through` (inbound message ID being answered, unchecked when omitted). It returns `message` on delivery to Plow. A stale reply returns `sent: false` and `newer` as a normal tool result. No files were uploaded or messages sent on refusal. Read the new messages (oldest first) and reconsider before retrying at most once with the last uid. The first session's server in a folder is the agent: it takes the folder's lock until it ends, and every inbound message of the agent's chats arrives in that session as a prompt. So does a note, at start and on a reconnect after at least a minute without hearing from Plow, that texts sent while it wasn't receiving may not have been shown. The agent shows as typing in a chat when it calls `typing` there, until it sends or reacts there or about 90 seconds pass. Until plow's plugin calls `inbox` at this plow's protocol, the server neither receives nor takes the lock, and every tool answers needs_setup. In a later session in the folder, every tool answers folder_in_use; with PLOW_RECEIVE=off, receiving_off.",
        side_effects: Some(
            "Writes plow's plugin under $PLOW_HOME/claude/plugin where it differs from this plow's; the next Claude Code session reads it when its PLOW_HOME is the one plow install claude had. Holds a lock under $PLOW_HOME/claude/receive while it receives, and keeps there how far each chat was handed over.",
        ),
        retry: "Claude Code starts it from plow's plugin; run plow install claude to install that.",
        examples: &[],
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

/// The command `path` names, from the root. Hidden ones are internal.
fn find<'a>(root: &'a clap::Command, path: &[String]) -> Option<&'a clap::Command> {
    path.iter().try_fold(root, |command, word| {
        command
            .find_subcommand(word)
            .filter(|sub| !sub.is_hide_set())
    })
}

/// Every command under `command` (itself included) that runs, with its id.
/// Hidden ones are internal.
fn collect<'a>(
    command: &'a clap::Command,
    path: &[String],
    out: &mut Vec<(String, &'a clap::Command)>,
) {
    if !command.is_subcommand_required_set() {
        out.push((path.join("."), command));
    }
    for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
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
        .filter(|arg| !arg.is_hide_set())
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
