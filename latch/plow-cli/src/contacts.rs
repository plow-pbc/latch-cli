//! `plow contacts list|set`: the owner's contact book in Plow, as the agent.

use serde_json::json;

use crate::api::Client;
use crate::auth::Sources;
use crate::cli::ContactsCommand;
use crate::failure::Failure;
use crate::output::print_json;

pub async fn run(command: ContactsCommand, pretty: bool) -> Result<(), Failure> {
    let client = Client::connect(&Sources::from_env()).await?;
    match command {
        ContactsCommand::List => {
            let contacts = client.contacts().await?;
            print_json(&json!({ "contacts": contacts }), pretty);
        }
        ContactsCommand::Set(args) => {
            let (name, relationship) = (args.name.as_deref(), args.relationship.as_deref());
            let contact = client.set_contact(&args.handle, name, relationship).await?;
            print_json(&json!({ "contact": contact }), pretty);
        }
    }
    Ok(())
}
