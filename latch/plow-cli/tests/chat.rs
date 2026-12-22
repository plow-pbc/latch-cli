//! The chat client against a stub Plow: `plow chat …` as an agent runs it,
//! and the library's start and receive calls.

mod support;

use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use plow_cli::auth::Sources;
use plow_cli::listen::{Event, listen};
use serde_json::{Value, json};
use support::{CHAT, LINE, Stub};

/// `plow ARGS` with only `vars` in its environment and a home of its own,
/// with `stdin` on its stdin.
fn plow(vars: &[(&str, &str)], args: &[&str], stdin: &str) -> Output {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_plow"))
        .args(args)
        .env_clear()
        .env("HOME", home.path())
        .envs(vars.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// The one JSON object on stdout, with stderr empty and exit 0.
fn answer(out: Output) -> Value {
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The one error line, checked to name the exit, with stdout empty.
fn error(out: Output) -> Value {
    assert!(out.stdout.is_empty(), "{out:?}");
    let line: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(line["error"]["exit"], out.status.code().unwrap());
    line["error"].clone()
}

#[test]
fn read_through_checks_inbound_history_across_pages() {
    let stub = Stub::start("");
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let first = stub.inbound("Start");
    for _ in 0..100 {
        stub.inbound("Change");
    }
    let last = stub.inbound("Wait");
    let send = |id, body| {
        plow(
            &token,
            &["chat", "send", CHAT, body, "--read-through", id],
            "",
        )
    };
    let refused = answer(send(first["uid"].as_str().unwrap(), "Reply"));
    assert_eq!(refused["sent"], false);
    assert_eq!(refused["newer"].as_array().unwrap().len(), 101);
    assert_eq!(refused["newer"][100]["uid"], last["uid"]);
    assert_eq!(
        error(send("msg_missing", "Reply"))["code"],
        "no_such_message"
    );
    let current = last["uid"].as_str().unwrap();
    for body in ["Reply", "Follow up"] {
        assert_eq!(answer(send(current, body))["message"]["body"], body);
    }
    stub.answer("GET", &format!("/v1/chats/{CHAT}/messages"), 503, json!({}));
    assert_eq!(error(send(current, "Blocked"))["code"], "plow_unreachable");
    let posts: Vec<_> = stub
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.path.ends_with("/messages"))
        .collect();
    assert_eq!(posts.len(), 2);
    assert!(posts.iter().all(|r| r.body.get("read_through").is_none()));
}

#[test]
fn a_token_agent_lists_reads_and_sends() {
    let stub = Stub::start("");
    // Codes and links keep their underscores both ways.
    let code = "CODE_1#STATE_2 then a_";
    let link = "https://plow.example/sign_in?code=CODE_1#STATE_2";
    stub.inbound(code);
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];

    let chats = answer(plow(&token, &["chat", "list"], ""));
    assert_eq!(chats["chats"][0]["uid"], CHAT);
    assert_eq!(chats["chats"][0]["display_name"], Value::Null);

    let sent = answer(plow(&token, &["chat", "send", CHAT, "-"], link));
    assert_eq!(sent["message"]["body"], link);
    assert_eq!(sent["message"]["direction"], "outbound");
    assert_eq!(sent["message"]["status"], "received");
    assert_eq!(sent["message"]["attachments"], json!([]));

    let page = answer(plow(&token, &["chat", "read", CHAT, "--limit", "1"], ""));
    assert_eq!(page["chat_uid"], CHAT);
    assert_eq!(page["messages"][0]["uid"], sent["message"]["uid"]);
    let before = page["next_before"].as_str().unwrap();
    let older = answer(plow(
        &token,
        &["chat", "read", CHAT, "--before", before],
        "",
    ));
    assert_eq!(older["messages"][0]["body"], code);
    assert_eq!(older["next_before"], Value::Null);

    let requests = stub.requests();
    assert!(
        requests
            .iter()
            .all(|r| r.authorization.as_deref() == Some("Bearer tok"))
    );
    assert_eq!(requests[0].path, "/v1/agents/me");
}

#[test]
fn download_saves_a_files_bytes_by_its_attachments_uid() {
    let stub = Stub::start("/plow");
    let photo = stub.inbound_file(Some("IMG 1.JPG"), &[0xff, 0xd8, 0x00, 0x01]);
    let sneaky = stub.inbound_file(Some("../../outside.jpg"), b"x");
    let nameless = stub.inbound_file(None, b"y");
    stub.inbound("after the files");
    let home = tempfile::tempdir().unwrap();
    let vars = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
        ("PLOW_HOME", home.path().to_str().unwrap()),
    ];
    let folder = tempfile::tempdir().unwrap();
    let to = folder.path().to_str().unwrap();

    let saved = answer(plow(
        &vars,
        &["chat", "download", CHAT, "att_1", "--to", to],
        "",
    ));
    let path = folder.path().join("att_1.JPG");
    assert_eq!(saved["path"], path.to_str().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), [0xff, 0xd8, 0x00, 0x01]);
    assert_eq!(saved["size_bytes"], 4);
    assert_eq!(saved["uid"], "att_1");
    assert_eq!(saved["message_uid"], photo["uid"]);
    assert_eq!(saved["filename"], "IMG 1.JPG");
    assert_eq!(saved["content_type"], "image/jpeg");

    // A sender's filename gives only its extension.
    let kept = answer(plow(
        &vars,
        &["chat", "download", CHAT, "att_2", "--to", to],
        "",
    ));
    assert_eq!(
        kept["path"],
        folder.path().join("att_2.jpg").to_str().unwrap()
    );
    assert_eq!(kept["message_uid"], sneaky["uid"]);
    // Without --to, plow's own folder; without a filename, the uid alone.
    let plain = answer(plow(&vars, &["chat", "download", CHAT, "att_3"], ""));
    let default = home.path().join("files/att_3");
    assert_eq!(plain["path"], default.to_str().unwrap());
    assert_eq!(plain["message_uid"], nameless["uid"]);
    assert_eq!(std::fs::read(default).unwrap(), b"y");
}

#[test]
fn the_credential_goes_with_a_file_link_only_to_plows_own_origin() {
    let stub = Stub::start("/plow");
    let elsewhere = Stub::start("");
    let mut message = elsewhere.inbound_file(Some("a.png"), b"png");
    stub.inbound_file(Some("b.png"), b"home");
    let link = message["attachments"][0]["url"]
        .as_str()
        .unwrap()
        .to_string();
    message["attachments"][0]["url"] = format!("{}{link}", elsewhere.base).into();
    message["attachments"][0]["uid"] = "att_9".into();
    let page =
        |messages: Value| json!({"object": "list", "data": messages, "has_more": false, "url": ""});
    let mut home_message = stub.inbound("x");
    home_message["attachments"] = json!([{"uid": "att_1", "filename": "b.png", "status": "received",
        "url": format!("/v1/chats/{CHAT}/attachments/att_1/content?exp=1&sig=s")}]);
    stub.answer(
        "GET",
        &format!("/v1/chats/{CHAT}/messages"),
        200,
        page(json!([message, home_message])),
    );
    let vars = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let folder = tempfile::tempdir().unwrap();
    let to = folder.path().to_str().unwrap();

    answer(plow(
        &vars,
        &["chat", "download", CHAT, "att_9", "--to", to],
        "",
    ));
    answer(plow(
        &vars,
        &["chat", "download", CHAT, "att_1", "--to", to],
        "",
    ));
    assert_eq!(
        std::fs::read(folder.path().join("att_9.png")).unwrap(),
        b"png"
    );
    assert_eq!(
        std::fs::read(folder.path().join("att_1.png")).unwrap(),
        b"home"
    );
    let fetched = |stub: &Stub| {
        (stub.requests().into_iter())
            .find(|r| r.path.contains("/content?"))
            .unwrap()
            .authorization
    };
    assert_eq!(fetched(&elsewhere), None);
    assert_eq!(fetched(&stub).as_deref(), Some("Bearer tok"));
}

#[test]
fn a_file_plow_has_no_link_to_is_an_error() {
    let stub = Stub::start("");
    let vars = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let folder = tempfile::tempdir().unwrap();
    let to = folder.path().to_str().unwrap();
    let download = |uid: &str| plow(&vars, &["chat", "download", CHAT, uid, "--to", to], "");

    let unknown = error(download("att_9"));
    assert_eq!(
        (unknown["code"].as_str(), unknown["exit"].as_u64()),
        (Some("no_such_attachment"), Some(2))
    );
    let mut failed = stub.inbound_file(Some("a.jpg"), b"x");
    failed["attachments"][0]["url"] = Value::Null;
    failed["attachments"][0]["status"] = "failed".into();
    let page = json!({"object": "list", "data": [failed], "has_more": false, "url": ""});
    stub.answer("GET", &format!("/v1/chats/{CHAT}/messages"), 200, page);
    let unlinked = error(download("att_1"));
    assert_eq!(
        (unlinked["code"].as_str(), unlinked["status"].as_str()),
        (Some("failed"), Some("failed"))
    );
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[test]
fn react_puts_an_emoji_on_a_message_and_takes_it_off() {
    let stub = Stub::start("");
    let uid = stub.inbound("Lunch?")["uid"].as_str().unwrap().to_string();
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let react = |args: &[&str]| {
        let mut all = vec!["chat", "react", CHAT, uid.as_str()];
        all.extend_from_slice(args);
        plow(&token, &all, "")
    };

    let eyes = answer(react(&["--emoji", "👀"]));
    assert_eq!(eyes["chat_uid"], CHAT);
    assert_eq!(eyes["message_uid"], uid.as_str());
    assert_eq!(eyes["reactions"][0]["type"], "custom");
    assert_eq!(eyes["reactions"][0]["custom_emoji"], "👀");
    let done = answer(react(&["--emoji", "✅"]));
    assert_eq!(done["reactions"].as_array().unwrap().len(), 1);
    assert_eq!(done["reactions"][0]["custom_emoji"], "✅");
    let removed = answer(react(&["--remove"]));
    assert_eq!(removed["reactions"], json!([]));

    let bodies: Vec<Value> = (stub.requests().into_iter())
        .filter(|r| r.path.ends_with("/reactions"))
        .map(|r| r.body)
        .collect();
    assert_eq!(
        bodies,
        [
            json!({"operation": "add", "type": "custom", "custom_emoji": "👀"}),
            json!({"operation": "add", "type": "custom", "custom_emoji": "✅"}),
            json!({"operation": "remove", "type": "like"}),
        ]
    );

    assert_eq!(error(react(&[]))["code"], "usage");
    assert_eq!(
        error(react(&["--emoji", "👀", "--remove"]))["code"],
        "usage"
    );
    let gone = error(plow(
        &token,
        &["chat", "react", CHAT, "msg_9", "--emoji", "👀"],
        "",
    ));
    assert_eq!(
        (gone["code"].as_str(), gone["exit"].as_u64()),
        (Some("no_such_message"), Some(2))
    );
}

#[test]
fn proxied_with_only_a_base_sends_the_placeholder_and_keeps_the_path() {
    let stub = Stub::start("/plow");
    let proxied = [("PLOW_API_BASE", stub.base.as_str())];
    let sent = answer(plow(&proxied, &["chat", "send", CHAT, "hi"], ""));
    assert_eq!(sent["message"]["body"], "hi");
    let requests = stub.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[1].path, format!("/v1/chats/{CHAT}/messages"));
    assert!(
        requests
            .iter()
            .all(|r| r.authorization.as_deref() == Some("Bearer proxied"))
    );
}

#[test]
fn the_home_file_holds_the_token_and_its_base() {
    let stub = Stub::start("");
    let home = tempfile::tempdir().unwrap();
    let file = format!(
        "PLOW_API_BASE={}\nPLOW_AGENT_TOKEN=from-file\n# plow-agent-uid: agt_1\n",
        stub.base
    );
    let named = home.path().join("agent.env");
    std::fs::write(&named, file).unwrap();
    // The home file, and the same file named by PLOW_TOKEN_FILE.
    for vars in [
        [("PLOW_HOME", home.path().to_str().unwrap())],
        [("PLOW_TOKEN_FILE", named.to_str().unwrap())],
    ] {
        let before = stub.requests().len();
        answer(plow(&vars, &["chat", "list"], ""));
        assert_eq!(
            stub.requests()[before].authorization.as_deref(),
            Some("Bearer from-file")
        );
    }
}

#[test]
fn each_failure_is_one_error_line_with_its_code_and_exit() {
    let none = error(plow(&[], &["chat", "list"], ""));
    assert_eq!(
        (none["code"].as_str(), none["exit"].as_u64()),
        (Some("no_credential"), Some(2))
    );
    assert!(none["next"].as_str().unwrap().contains("agent.env"));

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let gone = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let unreachable = error(plow(&[("PLOW_API_BASE", &gone)], &["chat", "list"], ""));
    assert_eq!(unreachable["code"], "plow_unreachable");

    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "two\nlines\n").unwrap();
    let malformed = [
        ("PLOW_API_BASE", gone.as_str()),
        ("PLOW_TOKEN_FILE", file.path().to_str().unwrap()),
    ];
    let malformed = error(plow(&malformed, &["chat", "list"], ""));
    assert_eq!(malformed["code"], "no_credential");
    assert!(!malformed["message"].as_str().unwrap().contains("lines"));

    let stub = Stub::start("");
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let unknown = error(plow(&token, &["chat", "read", "cht_nope"], ""));
    assert_eq!(
        (unknown["code"].as_str(), unknown["exit"].as_u64()),
        (Some("no_such_chat"), Some(2))
    );
    let not_a_uid = error(plow(&token, &["chat", "read", "../agents"], ""));
    assert_eq!(not_a_uid["code"], "usage");
    let too_many = error(plow(&token, &["chat", "read", CHAT, "--limit", "101"], ""));
    assert_eq!(too_many["code"], "usage");

    answer(plow(&token, &["chat", "send", CHAT, "Done."], ""));
    let repeat = error(plow(&token, &["chat", "send", CHAT, "Done."], ""));
    assert_eq!(
        (repeat["code"].as_str(), repeat["exit"].as_u64()),
        (Some("repeat"), Some(1))
    );
    assert_eq!(repeat["uid"], "msg_1");

    stub.answer(
        "POST",
        "/v1/chats/",
        502,
        json!({"error": {"message": "provider timeout"}}),
    );
    let unknown = error(plow(&token, &["chat", "send", CHAT, "Again?"], ""));
    assert_eq!(
        (unknown["code"].as_str(), unknown["exit"].as_u64()),
        (Some("outcome_unknown"), Some(5))
    );
    assert_eq!(unknown["next"], format!("plow chat read {CHAT}"));
    // Plow's own "the provider may have sent it".
    let provider = json!({"error": {"code": "provider_send_failed", "message": "unconfirmed"}});
    stub.answer("POST", "/v1/chats/", 424, provider);
    let unknown = error(plow(&token, &["chat", "send", CHAT, "Again?"], ""));
    assert_eq!(unknown["code"], "outcome_unknown");

    stub.answer(
        "GET",
        "/v1/agents/me",
        401,
        json!({"detail": "Invalid token"}),
    );
    let denied = error(plow(&token, &["chat", "list"], ""));
    assert_eq!(
        (denied["code"].as_str(), denied["exit"].as_u64()),
        (Some("plow_denied"), Some(4))
    );
}

#[test]
fn only_an_agent_with_a_line_is_an_agent() {
    let owner = Stub::start("");
    owner.answer(
        "GET",
        "/v1/agents/me",
        404,
        json!({"detail": "Assistant not found"}),
    );
    let portal = Stub::start("");
    portal.answer(
        "GET",
        "/v1/agents/me",
        403,
        json!({"detail": "Not enough permissions"}),
    );
    let latch_only = Stub::start("");
    latch_only.answer(
        "GET",
        "/v1/agents/me",
        200,
        json!({"agent": {"uid": "agt_2", "name": "L"}}),
    );
    for stub in [owner, portal, latch_only] {
        let token = [
            ("PLOW_API_BASE", stub.base.as_str()),
            ("PLOW_AGENT_TOKEN", "tok"),
        ];
        let refused = error(plow(&token, &["chat", "list"], ""));
        assert_eq!(
            (refused["code"].as_str(), refused["exit"].as_u64()),
            (Some("not_an_agent"), Some(2))
        );
        assert_eq!(stub.requests().len(), 1, "nothing after the identity check");
    }
}

fn sources(stub: &Stub) -> Sources {
    let base = stub.base.clone();
    Sources::from_vars(move |name| (name == "PLOW_API_BASE").then(|| base.clone()))
}

#[test]
fn chat_create_texts_the_members_from_the_agents_line_and_prints_the_chat() {
    let stub = Stub::start("");
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let args = [
        "chat",
        "create",
        "-",
        "--member",
        "+15550100",
        "--member",
        "a@example.com",
        "--idempotency-key",
        "intro-1",
    ];
    let started = answer(plow(&token, &args, "Hello both"));
    assert_eq!(started["chat"]["uid"], "cht_new");
    assert_eq!(started["created"], true);
    let request = stub.requests().pop().unwrap();
    let expected = json!({
        "line_uid": LINE, "members": ["+15550100", "a@example.com"], "body": "Hello both",
        "trusted": false, "idempotency_key": "intro-1",
    });
    assert_eq!(request.body, expected);

    let trusted = [
        "chat",
        "create",
        "Hi",
        "--member",
        "+15550100",
        "--idempotency-key",
        "k",
        "--trusted",
    ];
    answer(plow(&token, &trusted, ""));
    let request = stub.requests().pop().unwrap();
    assert_eq!(
        (
            request.body["body"].as_str(),
            request.body["trusted"].as_bool()
        ),
        (Some("Hi"), Some(true))
    );

    let no_key = error(plow(
        &token,
        &["chat", "create", "Hi", "--member", "+15550100"],
        "",
    ));
    assert_eq!(no_key["code"], "usage");
    stub.answer(
        "POST",
        "/v1/chats",
        424,
        json!({"error": {"message": "unconfirmed"}}),
    );
    let unknown = error(plow(&token, &args, "Hello both"));
    assert_eq!(unknown["code"], "outcome_unknown");
    assert!(
        unknown["message"]
            .as_str()
            .unwrap()
            .contains("same idempotency key")
    );
}

/// Waits for `events` to hold `n` events.
async fn wait_for(events: &Mutex<Vec<Event>>, n: usize) -> Vec<Event> {
    for _ in 0..200 {
        let seen = events.lock().unwrap().clone();
        if seen.len() >= n {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("only {:?}", events.lock().unwrap());
}

fn uids(events: &[Event]) -> Vec<String> {
    let uid = |event: &Event| match event {
        Event::Message(message) => message.uid.clone(),
        // Again: with when Plow was last heard from before.
        Event::Ready { heard: Some(_) } => "Ready again".into(),
        Event::Ready { heard: None } => "Ready".into(),
        other => format!("{other:?}"),
    };
    events.iter().map(uid).collect()
}

#[tokio::test]
async fn it_receives_live_then_catches_up_after_a_dropped_socket_once_each() {
    let stub = Arc::new(Stub::start("/plow"));
    stub.inbound("first");
    let events = Arc::new(Mutex::new(Vec::new()));
    let cursor = Arc::new(Mutex::new("msg_1".to_string()));
    let receiving = {
        let (sources, events, cursor) = (sources(&stub), events.clone(), cursor.clone());
        tokio::spawn(async move {
            let cursors = || vec![(CHAT.to_string(), cursor.lock().unwrap().clone())];
            listen(&sources, cursors, |event| {
                events.lock().unwrap().push(event)
            })
            .await
        })
    };
    wait_for(&events, 1).await;

    let live = stub.inbound("live");
    stub.push(&live);
    stub.push(&live);
    let seen = wait_for(&events, 2).await;
    assert_eq!(uids(&seen), ["Ready", "msg_2"]);
    *cursor.lock().unwrap() = "msg_2".into();

    stub.drop_sockets();
    stub.inbound("while down");
    let seen = wait_for(&events, 4).await;
    assert_eq!(uids(&seen), ["Ready", "msg_2", "msg_3", "Ready again"]);
    receiving.abort();

    let requests = stub.requests();
    let tickets: Vec<_> = requests
        .iter()
        .filter(|r| r.path == "/v1/ws/ticket")
        .collect();
    assert_eq!(tickets.len(), 2, "a fresh ticket for each connect");
    assert!(tickets.iter().all(|r| r.body == json!({})));
    let sockets: Vec<_> = requests
        .iter()
        .filter(|r| r.path.starts_with("/v1/ws?"))
        .collect();
    assert_eq!(sockets[1].path, "/v1/ws?ticket=tkt_2");
    assert_eq!(
        sockets[0].authorization, None,
        "the ticket alone opens the socket"
    );
}

#[tokio::test]
async fn history_is_read_after_plows_connected_frame() {
    let stub = Arc::new(Stub::start(""));
    stub.inbound("before");
    stub.hold_connected(true);
    let events = Arc::new(Mutex::new(Vec::new()));
    let receiving = {
        let (sources, events) = (sources(&stub), events.clone());
        tokio::spawn(async move {
            let cursors = || vec![(CHAT.to_string(), "msg_1".to_string())];
            listen(&sources, cursors, |event| {
                events.lock().unwrap().push(event)
            })
            .await
        })
    };
    while !stub
        .requests()
        .iter()
        .any(|r| r.path.starts_with("/v1/ws?"))
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Upgraded, but Plow has not said `connected`: this one is in neither
    // a history read made now nor the live frames.
    stub.inbound("during the handshake");
    stub.hold_connected(false);
    let seen = wait_for(&events, 2).await;
    receiving.abort();
    assert_eq!(uids(&seen), ["msg_2", "Ready"]);
}

#[tokio::test]
async fn a_cursor_gone_from_history_is_a_gap() {
    let stub = Stub::start("");
    stub.inbound("only");
    let mut events = Vec::new();
    let cursors = || vec![(CHAT.to_string(), "msg_gone".to_string())];
    let sources = sources(&stub);
    let receiving = listen(&sources, cursors, |event| events.push(event));
    let _ = tokio::time::timeout(Duration::from_millis(500), receiving).await;
    assert_eq!(
        events,
        [
            Event::Gap {
                chat_uid: CHAT.into()
            },
            Event::Ready { heard: None }
        ]
    );
}

#[tokio::test]
async fn a_refused_credential_ends_receiving() {
    let stub = Stub::start("");
    stub.answer("POST", "/v1/ws/ticket", 401, json!({"detail": "revoked"}));
    let failure = listen(&sources(&stub), Vec::new, |_| {}).await;
    assert_eq!(failure.code.name, "plow_denied");
}

#[test]
fn send_uploads_each_file_then_sends_them_with_the_text() {
    let stub = Stub::start("/plow");
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let folder = tempfile::tempdir().unwrap();
    let photo = folder.path().join("View.JPG");
    std::fs::write(&photo, [0xff, 0xd8, 0xff, 0x00]).unwrap();
    let notes = folder.path().join("notes.txt");
    std::fs::write(&notes, "a_b").unwrap();
    let (photo, notes) = (photo.to_str().unwrap(), notes.to_str().unwrap());

    let sent = answer(plow(
        &token,
        &[
            "chat", "send", CHAT, "The view", "--file", photo, "--file", notes,
        ],
        "",
    ));
    let attachments = &sent["message"]["attachments"];
    assert_eq!(sent["message"]["body"], "The view");
    assert_eq!(attachments[0]["filename"], "View.JPG");
    assert_eq!(attachments[0]["content_type"], "image/jpeg");
    assert_eq!(attachments[1]["content_type"], "text/plain");
    assert_eq!(attachments[1]["size_bytes"], 3);
    let requests = stub.requests();
    let uploads: Vec<_> = requests.iter().filter(|r| r.method == "PUT").collect();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0].raw, [0xff, 0xd8, 0xff, 0x00]);
    // The signed URL is the credential; the agent's token stays home.
    assert!(uploads.iter().all(|r| r.authorization.is_none()));
    let send = requests.last().unwrap();
    assert_eq!(send.body["attachment_uids"], json!(["att_1", "att_2"]));

    let alone = answer(plow(&token, &["chat", "send", CHAT, "--file", photo], ""));
    assert_eq!(alone["message"]["body"], "");
    assert_eq!(alone["message"]["attachments"][0]["uid"], "att_3");
}

#[test]
fn a_file_plow_cant_take_or_cant_upload_sends_nothing() {
    let stub = Stub::start("");
    let token = [
        ("PLOW_API_BASE", stub.base.as_str()),
        ("PLOW_AGENT_TOKEN", "tok"),
    ];
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| {
        let path = folder.path().join(name);
        std::fs::write(&path, "x").unwrap();
        path.to_str().unwrap().to_string()
    };
    let (odd, photo) = (file("run.exe"), file("a.png"));
    let sends = || {
        (stub.requests().iter())
            .filter(|r| r.path == format!("/v1/chats/{CHAT}/messages"))
            .count()
    };

    let refused = error(plow(
        &token,
        &["chat", "send", CHAT, "hi", "--file", &odd],
        "",
    ));
    assert_eq!(refused["code"], "usage");
    assert!(refused["message"].as_str().unwrap().contains("run.exe"));
    let mut five = vec!["chat", "send", CHAT, "hi"];
    for _ in 0..5 {
        five.extend(["--file", photo.as_str()]);
    }
    assert_eq!(error(plow(&token, &five, ""))["code"], "usage");
    let missing = folder.path().join("gone.png");
    let missing = missing.to_str().unwrap();
    assert_eq!(
        error(plow(&token, &["chat", "send", CHAT, "--file", missing], ""))["code"],
        "usage"
    );
    assert_eq!(
        error(plow(&token, &["chat", "send", CHAT], ""))["code"],
        "usage"
    );

    stub.answer("PUT", "/upload/", 403, json!({}));
    let lost = error(plow(
        &token,
        &["chat", "send", CHAT, "hi", "--file", &photo],
        "",
    ));
    assert_eq!(
        (lost["code"].as_str(), lost["exit"].as_u64()),
        (Some("failed"), Some(1))
    );
    assert_eq!(sends(), 0);
}
