//! Plow's chat API, as the agent: who it is, its chats, their messages, a
//! send, and a new chat. Every call goes to the credential's base and
//! nowhere else but for a file's bytes: an upload goes to the signed URL
//! Plow gives, and a download from a link Plow gives elsewhere, neither
//! carrying the credential. Redirects are off.

use std::path::{Path, PathBuf};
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
/// How long one file's bytes may take, up or down.
const FILE_WITHIN: Duration = Duration::from_secs(10 * 60);

/// The agent a credential belongs to, and the line it speaks on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Agent {
    pub uid: String,
    pub name: String,
    pub line_uid: String,
    /// When Plow made the agent, if it says.
    #[serde(skip)]
    pub created_at: Option<jiff::Timestamp>,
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
    /// Every reaction on the message now, each with its `actor`.
    #[serde(default)]
    pub reactions: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    pub uid: String,
    pub display_name: Option<String>,
    /// The chat's trusted setting in Plow.
    pub trusted: bool,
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

/// How many pages of 100 to search for a reply target or attachment.
const SEARCHED_PAGES: usize = 10;

/// A file saved from a chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Downloaded {
    pub path: PathBuf,
    pub size_bytes: usize,
    /// The attachment's uid.
    pub uid: String,
    /// The message it came with.
    pub message_uid: String,
    /// Its sender's name for it; null when the provider gave none.
    pub filename: Option<String>,
    pub content_type: Option<String>,
}

/// A message's reactions after the agent's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reacted {
    pub chat_uid: String,
    pub message_uid: String,
    /// Every reaction on the message now, the agent's included.
    pub reactions: Vec<Value>,
}

/// How many files one message takes.
pub const MAX_FILES: usize = 4;

/// The MIME types Plow takes for a file, by its extension.
const CONTENT_TYPES: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("gif", "image/gif"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
    ("webp", "image/webp"),
    ("ico", "image/x-icon"),
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("mpg", "video/mpeg"),
    ("mpeg", "video/mpeg"),
    ("m4v", "video/x-m4v"),
    ("avi", "video/x-msvideo"),
    ("3gp", "video/3gpp"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/x-m4a"),
    ("caf", "audio/x-caf"),
    ("wav", "audio/x-wav"),
    ("aif", "audio/aiff"),
    ("aiff", "audio/aiff"),
    ("aac", "audio/aac"),
    ("mid", "audio/midi"),
    ("midi", "audio/midi"),
    ("amr", "audio/amr"),
    ("pdf", "application/pdf"),
    ("pkpass", "application/vnd.apple.pkpass"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("vcf", "text/vcard"),
    ("rtf", "text/rtf"),
    ("csv", "text/csv"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("ics", "text/calendar"),
    ("doc", "application/msword"),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("xls", "application/vnd.ms-excel"),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("ppt", "application/vnd.ms-powerpoint"),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    ("pages", "application/x-iwork-pages-sffpages"),
    ("numbers", "application/x-iwork-numbers-sffnumbers"),
    ("key", "application/x-iwork-keynote-sffkey"),
    ("epub", "application/epub+zip"),
    ("xml", "text/xml"),
    ("json", "application/json"),
    ("zip", "application/zip"),
    ("gz", "application/x-gzip"),
];

/// The MIME type Plow takes for `file`, by its extension.
fn content_type(file: &Path) -> Result<&'static str, Failure> {
    let extension = (file.extension())
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match CONTENT_TYPES.iter().find(|(known, _)| *known == extension) {
        Some((_, content_type)) => Ok(content_type),
        None => {
            let known: Vec<&str> = CONTENT_TYPES
                .iter()
                .map(|(extension, _)| *extension)
                .collect();
            let message = format!(
                "Plow can't send {}: its extension is none of {}",
                file.display(),
                known.join(", ")
            );
            Err(Failure::new(code::usage, message))
        }
    }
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
    /// For a file's bytes, up or down: time for a large file, and the
    /// credential only when the request names it.
    files: reqwest::Client,
    credential: Credential,
    agent: Agent,
}

impl Client {
    /// Resolves the credential from `sources` and asks Plow whose it is.
    /// Only an agent's credential with a line is accepted.
    pub async fn connect(sources: &Sources) -> Result<Client, Failure> {
        Client::connect_with(auth::resolve(sources)?).await
    }

    /// Asks Plow whose `credential` is, as `connect` does.
    pub async fn connect_with(credential: Credential) -> Result<Client, Failure> {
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
            #[serde(default)]
            created_at: Option<String>,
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
            created_at: (me.agent.created_at).and_then(|at| at.parse().ok()),
        };
        let files = reqwest::Client::builder()
            .timeout(FILE_WITHIN)
            .connect_timeout(CONNECT_WITHIN)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("the HTTP client builds");
        Ok(Client {
            http,
            files,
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

    /// Compare before uploading or sending. A later arrival can still race the POST.
    pub(crate) async fn send_checked(
        &self,
        chat: &str,
        text: &str,
        files: &[PathBuf],
        read_through: Option<&str>,
    ) -> Result<Value, Failure> {
        if let Some(cursor) = read_through {
            let newer = self.newer_inbound(chat, cursor).await?;
            if !newer.is_empty() {
                return Ok(json!({"sent":false, "newer":newer}));
            }
        }
        Ok(json!({"message": self.send(chat, text, files).await?}))
    }

    async fn newer_inbound(&self, chat: &str, cursor: &str) -> Result<Vec<Message>, Failure> {
        let mut newer = Vec::new();
        let found = self
            .search_messages(chat, |mut message| {
                if message.direction != "inbound" {
                    return None;
                }
                if message.uid == cursor {
                    return Some(());
                }
                // Refusals keep attachment IDs for download, never signed links.
                for file in message
                    .attachments
                    .iter_mut()
                    .filter_map(Value::as_object_mut)
                {
                    file.remove("url");
                    file.remove("url_expires_at");
                }
                newer.push(message);
                None
            })
            .await?;
        if found.is_some() {
            newer.reverse();
            return Ok(newer);
        }
        Err(Failure::new(
            code::no_such_message,
            format!(
                "No inbound {cursor} in the newest {} messages of {chat}. Read the chat before replying.",
                SEARCHED_PAGES * 100
            ),
        ))
    }

    async fn search_messages<T>(
        &self,
        chat: &str,
        mut find: impl FnMut(Message) -> Option<T>,
    ) -> Result<Option<T>, Failure> {
        let mut before = None;
        for _ in 0..SEARCHED_PAGES {
            let page = self.read(chat, Some(100), before.as_deref()).await?;
            if let Some(found) = page.messages.into_iter().find_map(&mut find) {
                return Ok(Some(found));
            }
            before = page.next_before;
            if before.is_none() {
                break;
            }
        }
        Ok(None)
    }

    /// Sends `text` and `files` to `chat`, once: each file is uploaded
    /// first, and nothing is sent if one fails. Plow holds a repeat of this
    /// agent's last message: that is `repeat`, with the earlier message's
    /// `uid`.
    pub async fn send(
        &self,
        chat: &str,
        text: &str,
        files: &[PathBuf],
    ) -> Result<Message, Failure> {
        #[derive(Deserialize)]
        struct Sent {
            #[serde(default)]
            held: bool,
            #[serde(flatten)]
            message: Message,
        }
        let chat_uid = uid(chat)?;
        if files.len() > MAX_FILES {
            let message = format!("a message takes at most {MAX_FILES} files");
            return Err(Failure::new(code::usage, message));
        }
        let mut attachments = Vec::new();
        for file in files {
            attachments.push(self.upload(chat_uid, file).await?);
        }
        let path = format!("/chats/{chat_uid}/messages");
        let request = self
            .request(Method::POST, &path)
            // Exactly as written: Plow's default reads `_a_` as italics.
            .json(&json!({ "body": text, "format": "none", "attachment_uids": attachments }));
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

    /// Saves the bytes of `attachment`, a file sent in `chat`, in the
    /// folder `to` as `<uid><ext>`. Plow links them only from a
    /// message, for five minutes, so the newest pages of the chat are read
    /// for a fresh link.
    pub async fn download(
        &self,
        chat: &str,
        attachment: &str,
        to: &Path,
    ) -> Result<Downloaded, Failure> {
        let attachment = uid(attachment)?;
        let found = self
            .search_messages(chat, |message| {
                let record = message
                    .attachments
                    .into_iter()
                    .find(|a| a["uid"] == attachment)?;
                Some((message.uid, record))
            })
            .await?;
        let Some((message_uid, record)) = found else {
            let message = format!(
                "no attachment {attachment} in the newest {} messages of {chat}",
                SEARCHED_PAGES * 100
            );
            return Err(Failure::new(code::no_such_attachment, message));
        };
        let text = |name: &str| record[name].as_str().map(str::to_string);
        let (path, size_bytes) = self.save(&record, to).await?;
        Ok(Downloaded {
            path,
            size_bytes,
            uid: attachment.to_string(),
            message_uid,
            filename: text("filename"),
            content_type: text("content_type"),
        })
    }

    /// Saves the bytes of `attachment`, Plow's record of a file on a
    /// message, in the folder `to` as `<uid><ext>`, the extension its
    /// filename has: the file's path and size. Plow's link to the bytes is
    /// a signed path below the API's base; the credential goes only to
    /// Plow's own origin, never to a link elsewhere.
    async fn save(&self, attachment: &Value, to: &Path) -> Result<(PathBuf, usize), Failure> {
        let uid = uid(attachment["uid"].as_str().unwrap_or_default())?;
        let Some(link) = attachment["url"].as_str() else {
            let message = format!(
                "Plow has no link to {uid}'s bytes: the file failed, or was sent on WhatsApp"
            );
            let status = attachment["status"].clone();
            return Err(Failure::new(code::failed, message).detail("status", status));
        };
        let failed = |why: String| {
            Failure::new(code::failed, format!("the download of {uid} failed: {why}"))
        };
        let base = &self.credential.api_base;
        let url = match link.starts_with('/') {
            true => format!("{base}{link}"),
            false => link.to_string(),
        };
        let request = match same_origin(&url, base) {
            true => self.files.get(&url).bearer_auth(self.credential.bearer()),
            false => self.files.get(&url),
        };
        let response =
            (request.send().await).map_err(|err| failed(err.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(failed(format!("it answered {}", response.status())));
        }
        let bytes =
            (response.bytes().await).map_err(|err| failed(err.without_url().to_string()))?;
        // Letters and digits only, so a path holds no space or quote from a
        // sender's filename.
        let extension = (attachment["filename"].as_str().map(Path::new))
            .and_then(Path::extension)
            .and_then(|extension| extension.to_str())
            .filter(|extension| extension.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(|extension| format!(".{extension}"))
            .unwrap_or_default();
        let path = to.join(format!("{uid}{extension}"));
        let size_bytes = bytes.len();
        let (folder, written) = (to.to_path_buf(), path.clone());
        let write = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&folder)?;
            std::fs::write(&written, bytes)
        });
        (write.await.expect("the write does not panic")).map_err(|err| {
            let message = format!("cannot save {}: {err}", path.display());
            Failure::new(code::failed, message)
        })?;
        Ok((path, size_bytes))
    }

    /// Declares `file` on `chat` and puts its bytes where Plow says: the
    /// attachment's uid, for a send. Nothing is sent to the chat yet.
    async fn upload(&self, chat: &str, file: &Path) -> Result<String, Failure> {
        let unreadable = |err: std::io::Error| {
            let message = format!("cannot read {}: {err}", file.display());
            Failure::new(code::usage, message)
        };
        let path = file.to_path_buf();
        let read = tokio::task::spawn_blocking(move || std::fs::read(path));
        let bytes = (read.await.expect("the read does not panic")).map_err(unreadable)?;
        let filename = (file.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let content_type = content_type(file)?;
        #[derive(Deserialize)]
        struct Declared {
            uid: String,
            upload_url: String,
            #[serde(default)]
            upload_headers: std::collections::BTreeMap<String, String>,
        }
        let path = format!("/chats/{chat}/attachments");
        let request = self.request(Method::POST, &path).json(&json!({
            "filename": filename,
            "content_type": content_type,
            "size_bytes": bytes.len(),
        }));
        let declared: Declared = call(request, Kind::Read, code::no_such_chat).await?;
        // A signed URL, the provider's or Plow's: it carries no credential.
        let mut put = self.files.put(&declared.upload_url).body(bytes);
        for (name, value) in &declared.upload_headers {
            put = put.header(name, value);
        }
        let failed = |why: String| {
            let message = format!("the upload of {} failed: {why}", file.display());
            Failure::new(code::failed, message)
        };
        let response = put
            .send()
            .await
            .map_err(|err| failed(err.without_url().to_string()))?;
        if !response.status().is_success() {
            return Err(failed(format!("it answered {}", response.status())));
        }
        Ok(declared.uid)
    }

    /// Shows (`start`) or clears (`stop`) the agent's typing indicator in
    /// `chat`.
    pub async fn typing(&self, chat: &str, action: &str) -> Result<(), Failure> {
        let path = format!("/chats/{}/typing", uid(chat)?);
        let request = (self.request(Method::POST, &path)).json(&json!({ "action": action }));
        let _: Value = call(request, Kind::Read, code::no_such_chat).await?;
        Ok(())
    }

    /// Puts `emoji` on `message` in `chat` as the agent, replacing the
    /// agent's own reaction there, or with `remove` takes the agent's off.
    /// Either can be sent again: the agent has one reaction a message.
    pub async fn react(
        &self,
        chat: &str,
        message: &str,
        emoji: Option<&str>,
        remove: bool,
    ) -> Result<Reacted, Failure> {
        let body = match (emoji, remove) {
            // Plow takes off the agent's reaction whatever `type` says.
            (_, true) => json!({"operation": "remove", "type": "like"}),
            (Some(emoji), false) => {
                json!({"operation": "add", "type": "custom", "custom_emoji": emoji})
            }
            (None, false) => {
                let message = "name the emoji, or --remove".to_string();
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

/// Whether `url` is at the scheme, host and port of `base`.
fn same_origin(url: &str, base: &str) -> bool {
    let origin = |url: &str| {
        let url = reqwest::Url::parse(url).ok()?;
        Some((
            url.scheme().to_string(),
            url.host_str()?.to_string(),
            url.port_or_known_default(),
        ))
    };
    origin(url).is_some_and(|url| Some(url) == origin(base))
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
