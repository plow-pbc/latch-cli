//! `plow chat list|read|send|create|download|react`: the chat client's calls as commands.

use std::io::Read;

use serde_json::json;

use crate::api::Client;
use crate::auth::Sources;
use crate::cli::ChatCommand;
use crate::failure::{Failure, code};
use crate::output::print_json;

pub async fn run(command: ChatCommand, pretty: bool) -> Result<(), Failure> {
    let client = Client::connect(&Sources::from_env()).await?;
    match command {
        ChatCommand::List => {
            let chats = client.list_chats().await?;
            print_json(&json!({ "chats": chats }), pretty);
        }
        ChatCommand::Read(args) => {
            let before = args.before.as_deref();
            print_json(
                &client.read(&args.chat, Some(args.limit), before).await?,
                pretty,
            );
        }
        ChatCommand::Send(args) => {
            let text = match args.text.as_deref() {
                Some("-") => stdin()?,
                _ => args.text.unwrap_or_default(),
            };
            let result = client
                .send_checked(&args.chat, &text, &args.files, args.read_through.as_deref())
                .await?;
            print_json(&result, pretty);
        }
        ChatCommand::Create(args) => {
            let text = match args.text.as_str() {
                "-" => stdin()?,
                _ => args.text,
            };
            let key = &args.idempotency_key;
            let started = (client.create_chat(&args.members, &text, args.trusted, key)).await?;
            print_json(&started, pretty);
        }
        ChatCommand::Download(args) => {
            let to = args.to.unwrap_or_else(files);
            let saved = client.download(&args.chat, &args.attachment, &to).await?;
            print_json(&saved, pretty);
        }
        ChatCommand::React(args) => {
            let emoji = args.emoji.as_deref();
            let reacted = (client.react(&args.chat, &args.message, emoji, args.remove)).await?;
            print_json(&reacted, pretty);
        }
    }
    Ok(())
}

fn stdin() -> Result<String, Failure> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).map_err(|err| {
        Failure::new(
            code::usage,
            format!("cannot read the text from stdin: {err}"),
        )
    })?;
    Ok(text)
}

/// Where a file from a chat is saved unless told: `$PLOW_HOME/files`.
pub(crate) fn files() -> std::path::PathBuf {
    crate::claude::home().join("files")
}
