//! Plow's chat API, as the agent: who it is, its chats, their messages, a
//! send, and a new chat. Every call goes to the credential's base and
//! nowhere else; redirects are off.

use std::time::Duration;

use reqwest::{Method, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{self, Credential, Sources};
use crate::failure::{Code, Failure, code};

/// How long one call may take.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
const CONNECT_WITHIN: Duration = Duration::from_secs(10);

/// The agent a credential belongs to, and the line it speaks on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Agent {
    pub uid: String,
    pub name: String,
    pub line_uid: String,
}

/// Plow's message record, with the fields plow passes on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub uid: String,
    pub chat_uid: String,
    /// `inbound` from a person or another agent, `outbound` from this line.
    pub direction: String,
    pub body: String,
    /// Plow's sender: a `member` (with its `role`), an `agent` or `system`.
    pub sender: Value,
    pub created_at: String,
    /// `sent`, `delivered`, `received`, or `failed`: an outbound message
    /// Plow could not deliver.
    pub status: String,
    /// Plow's attachment records; a media-only message has an empty body.
    #[serde(default)]
    pub attachments: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    pub uid: String,
    pub display_name: Option<String>,
    pub participants: Vec<Value>,
}

/// One page of a chat, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Page {
    pub chat_uid: String,
    pub messages: Vec<Message>,
    /// The `before` that reads the next, older page; none at the start.
    pub next_before: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NewChat {
    pub chat: Chat,
    /// False when Plow found these people already had a chat on this line
    /// and the message went there.
    pub created: bool,
}

/// iMessage's tapbacks by Plow's names; any other reaction is an emoji.
pub const TAPBACKS: [&str; 6] = ["love", "like", "dislike", "laugh", "emphasize", "question"];

/// A message's reactions after the agent's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reacted {
    pub chat_uid: String,
    pub message_uid: String,
    /// Every reaction on the message now, the agent's included.
    pub reactions: Vec<Value>,
}

/// What a call that fails mid-way means: a read can be repeated, a send
/// may already have happened.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Read,
    Send,
}

/// A client for one agent, checked with Plow when it was made.
pub struct Client {
    http: reqwest::Client,
    credential: Credential,
    agent: Agent,
}

impl Client {
    /// Resolves the credential from `sources` and asks Plow whose it is.
    /// Only an agent's credential with a line is accepted.
    pub async fn connect(sources: &Sources) -> Result<Client, Failure> {
        let credential = auth::resolve(sources)?;
        let http = reqwest::Client::builder()
            .timeout(ANSWER_WITHIN)
            .connect_timeout(CONNECT_WITHIN)
            // A redirect must not carry the credential to another server.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("the HTTP client builds");
        #[derive(Deserialize)]
        struct Me {
            agent: Named,
            line: Option<Named>,
        }
        #[derive(Deserialize)]
        struct Named {
            uid: String,
            #[serde(default)]
            name: String,
        }
        let request = http
            .get(format!("{}/v1/agents/me", credential.api_base))
            .bearer_auth(credential.bearer());
        let me: Me = call(request, Kind::Read, code::not_an_agent).await?;
        let Some(line) = me.line else {
            return Err(not_an_agent());
        };
        let agent = Agent {
            uid: me.agent.uid,
            name: me.agent.name,
            line_uid: line.uid,
        };
        Ok(Client {
            http,
            credential,
            agent,
        })
    }

    pub fn agent(&self) -> &Agent {
        &self.agent
    }

    pub fn credential(&self) -> &Credential {
        &self.credential
    }

    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        (self.http)
            .request(method, format!("{}/v1{path}", self.credential.api_base))
            .bearer_auth(self.credential.bearer())
    }

    /// Every chat this agent can use.
    pub async fn list_chats(&self) -> Result<Vec<Chat>, Failure> {
        let request = self.request(Method::GET, "/chats");
        let list: List<Chat> = call(request, Kind::Read, code::failed).await?;
        Ok(list.data)
    }

    /// One page of `chat`, newest first: `limit` messages (Plow's default
    /// when none), older than the message `before` when given.
    pub async fn read(
        &self,
        chat: &str,
        limit: Option<u8>,
        before: Option<&str>,
    ) -> Result<Page, Failure> {
        // A body as its sender typed it: Plow's default, iMessage markdown,
        // escapes underscores and the like.
        let mut query = vec!["format=text_decorations".to_string()];
        query.extend(limit.map(|limit| format!("limit={limit}")));
        if let Some(before) = before {
            query.push(format!("starting_after={}", uid(before)?));
        }
        let path = format!("/chats/{}/messages?{}", uid(chat)?, query.join("&"));
        let request = self.request(Method::GET, &path);
        let list: List<Message> = call(request, Kind::Read, code::no_such_chat).await?;
        let next_before = (list.has_more)
            .then(|| list.data.last().map(|message| message.uid.clone()))
            .flatten();
        Ok(Page {
            chat_uid: chat.to_string(),
            messages: list.data,
            next_before,
        })
    }

    /// Sends `text` to `chat`, once. Plow holds a repeat of this agent's
    /// last message: that is `repeat`, with the earlier message's `uid`.
    pub async fn send(&self, chat: &str, text: &str) -> Result<Message, Failure> {
        #[derive(Deserialize)]
        struct Sent {
            #[serde(default)]
            held: bool,
            #[serde(flatten)]
            message: Message,
        }
        let path = format!("/chats/{}/messages", uid(chat)?);
        let request = self
            .request(Method::POST, &path)
            // Exactly as written: Plow's default reads `_a_` as italics.
            .json(&json!({ "body": text, "format": "none" }));
        let read = format!("plow chat read {chat}");
        let sent: Sent = call(request, Kind::Send, code::no_such_chat)
            .await
            .map_err(|failure| check_first(failure, &read))?;
        if sent.held {
            let message = "Plow held this message: it repeats one this agent just sent".into();
            return Err(Failure::new(code::repeat, message)
                .detail("uid", sent.message.uid)
                .next(&read));
        }
        // Plow answers with the markdown representation, which escapes what
        // went out as written; what went out is `text`.
        Ok(Message {
            body: text.to_string(),
            ..sent.message
        })
    }

    /// Shows (`start`) or clears (`stop`) the agent's typing indicator in
    /// `chat`.
    pub async fn typing(&self, chat: &str, action: &str) -> Result<(), Failure> {
        let path = format!("/chats/{}/typing", uid(chat)?);
        let request = (self.request(Method::POST, &path)).json(&json!({ "action": action }));
        let _: Value = call(request, Kind::Read, code::no_such_chat).await?;
        Ok(())
    }

    /// Puts `reaction` on `message` in `chat` as the agent, replacing the
    /// agent's own reaction there, or with `remove` takes the agent's off.
    /// Either can be sent again: the agent has one reaction a message.
    pub async fn react(
        &self,
        chat: &str,
        message: &str,
        reaction: Option<&str>,
        remove: bool,
    ) -> Result<Reacted, Failure> {
        let body = match (reaction, remove) {
            // Plow takes off the agent's reaction whatever `type` says.
            (_, true) => json!({"operation": "remove", "type": "like"}),
            (Some(tapback), false) if TAPBACKS.contains(&tapback) => {
                json!({"operation": "add", "type": tapback})
            }
            (Some(emoji), false) => {
                json!({"operation": "add", "type": "custom", "custom_emoji": emoji})
            }
            (None, false) => {
                let message = "name the reaction: a tapback or an emoji".to_string();
                return Err(Failure::new(code::usage, message));
            }
        };
        #[derive(Deserialize)]
        struct Reactions {
            #[serde(default)]
            reactions: Vec<Value>,
        }
        let path = format!("/chats/{}/messages/{}/reactions", uid(chat)?, uid(message)?);
        let request = self.request(Method::POST, &path).json(&body);
        let answer: Reactions = call(request, Kind::Read, code::no_such_chat).await?;
        Ok(Reacted {
            chat_uid: chat.to_string(),
            message_uid: message.to_string(),
            reactions: answer.reactions,
        })
    }

    /// Starts a chat on the agent's line with `members` (phone numbers or
    /// iMessage addresses; Plow adds the owner) by texting them `text`.
    /// Resent with the same `idempotency_key`, it reaches the same chat
    /// without a second text: the way to retry `outcome_unknown`.
    pub async fn create_chat(
        &self,
        members: &[String],
        text: &str,
        trusted: bool,
        idempotency_key: &str,
    ) -> Result<NewChat, Failure> {
        #[derive(Deserialize)]
        struct Created {
            #[serde(flatten)]
            chat: Chat,
            created: bool,
        }
        let request = self.request(Method::POST, "/chats").json(&json!({
            "line_uid": self.agent.line_uid,
            "members": members,
            "body": text,
            "trusted": trusted,
            "idempotency_key": idempotency_key,
        }));
        let created: Created =
            (call(request, Kind::Send, code::failed).await).map_err(|mut failure| {
                if failure.code == code::outcome_unknown {
                    failure.message +=
                        "; resend with the same idempotency key, which cannot text twice";
                }
                failure
            })?;
        Ok(NewChat {
            chat: created.chat,
            created: created.created,
        })
    }
}

/// Plow's list envelope.
#[derive(Deserialize)]
struct List<T> {
    data: Vec<T>,
    #[serde(default)]
    has_more: bool,
}

/// A chat's or message's uid, checked to be one before it goes in a URL.
fn uid(uid: &str) -> Result<&str, Failure> {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    match !uid.is_empty() && uid.chars().all(ok) {
        true => Ok(uid),
        false => Err(Failure::new(
            code::usage,
            format!("`{uid}` is not a Plow uid"),
        )),
    }
}

/// A send whose outcome is unknown says how to look before resending.
fn check_first(failure: Failure, read: &str) -> Failure {
    match failure.code == code::outcome_unknown {
        true => failure.next(read),
        false => failure,
    }
}

fn not_an_agent() -> Failure {
    let message = "this credential is not a Plow agent's with a line (an owner login, or a latch-only agent credential)";
    Failure::new(code::not_an_agent, message.into())
}

/// Sends `request` and reads its JSON answer. A 404 is `missing`.
pub(crate) async fn call<T: DeserializeOwned>(
    request: RequestBuilder,
    kind: Kind,
    missing: Code,
) -> Result<T, Failure> {
    let lost = |err: reqwest::Error| {
        // reqwest's own words name only the step; its causes say why.
        let err = err.without_url();
        let mut why = err.to_string();
        let mut cause = std::error::Error::source(&err);
        while let Some(err) = cause {
            why = format!("{why}: {err}");
            cause = err.source();
        }
        match kind == Kind::Send && !err.is_connect() {
            true => Failure::new(
                code::outcome_unknown,
                format!("lost Plow's answer to the send: {why}"),
            ),
            false => Failure::new(code::plow_unreachable, format!("cannot reach Plow: {why}")),
        }
    };
    let response = request.send().await.map_err(lost)?;
    let status = response.status();
    let body = response.bytes().await.map_err(lost)?;
    if status.is_success() {
        return serde_json::from_slice(&body).map_err(|err| {
            let message = format!("Plow's answer is not what plow expects: {err}");
            Failure::new(code::failed, message)
        });
    }
    let said = plow_said(&body);
    let failure =
        |code: Code, message: String| Failure::new(code, message).detail("status", status.as_u16());
    Err(match status {
        // A valid credential that is no agent's: an owner login is a 404,
        // a portal or desktop one a 403 before Plow looks.
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN if missing == code::not_an_agent => {
            not_an_agent()
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => failure(
            code::plow_denied,
            format!("Plow refused this agent's credential: {said}"),
        ),
        StatusCode::NOT_FOUND if plow_code(&body).as_deref() == Some("message_not_found") => {
            failure(
                code::no_such_message,
                format!("Plow has no such message in this chat: {said}"),
            )
        }
        StatusCode::NOT_FOUND if missing == code::no_such_chat => failure(
            missing,
            format!("Plow has no such chat for this agent: {said}"),
        ),
        StatusCode::NOT_FOUND => failure(missing, format!("Plow found nothing there: {said}")),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
            failure(code::usage, format!("Plow refused the request: {said}"))
        }
        // 424 is Plow's "the provider may have sent it".
        status
            if kind == Kind::Send
                && (status.is_server_error() || status == StatusCode::FAILED_DEPENDENCY) =>
        {
            failure(
                code::outcome_unknown,
                format!("Plow could not confirm the send: {said}"),
            )
        }
        status if status.is_server_error() => {
            failure(code::plow_unreachable, format!("Plow failed: {said}"))
        }
        _ => failure(code::failed, format!("Plow refused: {said}")),
    })
}

/// Plow's own code for an error: `error.code`.
fn plow_code(body: &[u8]) -> Option<String> {
    let json: Value = serde_json::from_slice(body).ok()?;
    json["error"]["code"].as_str().map(str::to_string)
}

/// Plow's own words for an error: `error.message`, or FastAPI's `detail`.
fn plow_said(body: &[u8]) -> String {
    let json: Value = serde_json::from_slice(body).unwrap_or_default();
    let detail = &json["detail"];
    let said = (json["error"]["message"].as_str())
        .or(detail.as_str())
        .or(detail[0]["msg"].as_str());
    said.unwrap_or("no reason given").to_string()
}
