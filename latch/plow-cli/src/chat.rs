//! `plow chat list|read|send|create`: the chat client's calls as commands.

use std::io::Read;

use serde_json::json;

use crate::api::{Client, Effect, EffectKind};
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
            let text = match args.text.as_str() {
                "-" => stdin()?,
                _ => args.text,
            };
            let effect = match (args.screen, args.bubble) {
                (Some(name), _) => Some(Effect {
                    kind: EffectKind::Screen,
                    name,
                }),
                (None, Some(name)) => Some(Effect {
                    kind: EffectKind::Bubble,
                    name,
                }),
                (None, None) => None,
            };
            let message = client.send(&args.chat, &text, effect.as_ref()).await?;
            print_json(&json!({ "message": message }), pretty);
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
