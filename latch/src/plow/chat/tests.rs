use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::*;
use crate::gate::fake::{
    self, AGENT, FakePlow, LINE, PLOW_BODY, World, agent_sender, member, message,
};

const CHAT: &str = "cht_dm";
const WITHIN: Duration = Duration::from_secs(30);

/// A Plow holding `CHAT` on the agent's line, with `messages` newest first.
fn plow_with(messages: Vec<Value>) -> FakePlow {
    let mut world = World::default();
    world.chats.insert(
        CHAT.into(),
        fake::chat(
            CHAT,
            LINE,
            &[member("Patrick", true), member("Dana", false)],
        ),
    );
    world.messages.insert(CHAT.into(), messages);
    fake::serve(world)
}

/// `count` messages from the owner, newest first, none of them `msg_cited`.
fn filler(count: usize) -> Vec<Value> {
    (0..count)
        .map(|n| message(CHAT, &format!("msg_{n}"), member("Patrick", true), "ok", 1))
        .collect()
}

/// The message pages `plow` was asked for.
fn pages(plow: &FakePlow) -> Vec<String> {
    plow.seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.contains("/messages"))
        .cloned()
        .collect()
}

#[tokio::test]
async fn reads_the_agents_line_and_the_chats_own_agent_and_members() {
    let plow = plow_with(vec![]);
    let client = plow.client();
    let read = Read::new(&client, WITHIN);
    assert_eq!(read.line(AGENT).await.unwrap(), LINE);
    let chat = read.chat(CHAT).await.unwrap();
    assert_eq!(chat.uid, CHAT);
    assert_eq!(chat.line(), Some(LINE));
    assert_eq!(
        chat.participants[1..],
        [
            Participant::Member {
                uid: "cpt_patrick".into(),
                role: Role::Owner,
                display_name: "Patrick".into()
            },
            Participant::Member {
                uid: "cpt_dana".into(),
                role: Role::Member,
                display_name: "Dana".into()
            },
        ]
    );
    let seen = plow.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        [
            format!("GET /v1/agents/{AGENT}"),
            format!("GET /v1/chats/{CHAT}")
        ]
    );
}

#[test]
fn a_chat_whose_first_participant_isnt_its_own_agent_has_no_line() {
    let mut chat = fake::chat(CHAT, LINE, &[]);
    chat["participants"][0]["relationship"] = "peer".into();
    let chat: Chat = serde_json::from_value(chat).unwrap();
    assert_eq!(chat.line(), None);
    let chat: Chat = serde_json::from_value(fake::chat(CHAT, LINE, &[])).unwrap();
    let only_members = Chat {
        participants: chat.participants[1..].to_vec(),
        ..chat
    };
    assert_eq!(only_members.line(), None);
}

#[tokio::test]
async fn finds_the_cited_message_with_every_sender_kind_and_reply() {
    let mut owner_yes = message(CHAT, "msg_yes", member("Patrick", true), "yes, send it", 1);
    let asked = message(CHAT, "msg_ask", agent_sender("self"), "send the report?", 3);
    owner_yes["reply_to"] = serde_json::json!({"part_index": null, "message": asked.clone()});
    let mut plow_said = message(CHAT, "msg_sys", Value::Null, "Dana joined", 0);
    plow_said["sender"] = serde_json::json!({"type": "system", "name": "Plow"});
    let plow = plow_with(vec![
        plow_said,
        message(
            CHAT,
            "msg_peer",
            agent_sender("peer"),
            "hi from Max's agent",
            0,
        ),
        message(CHAT, "msg_dana", member("Dana", false), "me too", 1),
        owner_yes,
        message(
            CHAT,
            "msg_cited",
            member("Patrick", true),
            "get the report",
            2,
        ),
        asked.clone(),
        message(CHAT, "msg_older", member("Patrick", true), "hello", 9),
    ]);
    let client = plow.client();
    let History::Found {
        earlier,
        from: read,
        ..
    } = Read::new(&client, WITHIN)
        .back_to(CHAT, "msg_cited")
        .await
        .unwrap()
    else {
        panic!("not found")
    };
    let uids: Vec<&str> = read.iter().map(|m| m.uid.as_str()).collect();
    assert_eq!(
        uids,
        ["msg_cited", "msg_yes", "msg_dana", "msg_peer", "msg_sys"]
    );
    let earlier: Vec<&str> = earlier.iter().map(|m| m.uid.as_str()).collect();
    assert_eq!(earlier, ["msg_older", "msg_ask"]);
    let owner = Sender::Member {
        uid: "cpt_patrick".into(),
        role: Role::Owner,
        display_name: "Patrick".into(),
    };
    assert_eq!(read[0].sender, owner);
    assert_eq!(read[0].body, "get the report");
    assert_eq!(
        read[2].sender,
        Sender::Member {
            uid: "cpt_dana".into(),
            role: Role::Member,
            display_name: "Dana".into()
        }
    );
    assert_eq!(
        read[3].sender,
        Sender::Agent {
            represents_participant_uid: None,
            relationship: Relationship::Peer
        }
    );
    assert_eq!(read[4].sender, Sender::System);
    assert!(read[0].reply_to.is_none());
    let answered = &read[1].reply_to.as_ref().unwrap().message;
    assert_eq!(answered.uid, "msg_ask");
    assert_eq!(answered.body, "send the report?");
    assert_eq!(
        answered.sender,
        Sender::Agent {
            represents_participant_uid: None,
            relationship: Relationship::Own
        }
    );
    assert!(read[1].created_at > read[0].created_at);
    assert_eq!(
        pages(&plow),
        [format!(
            "GET /v1/chats/{CHAT}/messages?limit=100&format=text_decorations"
        )]
    );
}

#[tokio::test]
async fn pages_back_from_the_oldest_message_read() {
    // A citation pages back, and one at the first page's end, whose earlier
    // messages need a further read.
    let first = format!("GET /v1/chats/{CHAT}/messages?limit=100&format=text_decorations");
    let page = |id| format!("{first}&starting_after={id}");
    // Then the newest page again, for what came meanwhile.
    let inside = vec![
        first.clone(),
        page("msg_99"),
        page("msg_199"),
        first.clone(),
    ];
    let edge = vec![first.clone(), page("msg_99"), first.clone()];
    for (at, oldest, count, expected) in [(230, 249, 19, inside), (97, 147, 50, edge)] {
        let mut messages = filler(250);
        messages[at] = message(CHAT, "msg_cited", member("Patrick", true), "go", 5);
        let plow = plow_with(messages);
        let stop = message(CHAT, "msg_late", member("Patrick", true), "stop", 0);
        plow.world.lock().unwrap().late = Some(stop);
        let History::Found {
            earlier,
            from,
            whole,
        } = Read::new(&plow.client(), WITHIN)
            .back_to(CHAT, "msg_cited")
            .await
            .unwrap()
        else {
            panic!("not found")
        };
        assert_eq!(whole, at < 100);
        assert_eq!(earlier.len(), count);
        assert_eq!(earlier[0].uid, format!("msg_{oldest}"));
        assert_eq!(earlier.last().unwrap().uid, format!("msg_{}", at + 1));
        assert_eq!(from.len(), at + 2);
        assert_eq!(from[0].uid, "msg_cited");
        assert_eq!(from[at].uid, "msg_late");
        assert_eq!(from[at + 1].uid, "msg_0");
        assert_eq!(pages(&plow), expected);
    }
}

/// A message not in the chat is looked for to the end of its history, or
/// until the page limit, whichever comes first.
#[tokio::test]
async fn a_missing_message_is_read_for_to_the_history_end_or_page_limit() {
    for (count, limited, requests) in [
        (150, false, 2),
        (PAGES * PAGE, false, PAGES),
        (PAGES * PAGE + 1, true, PAGES),
    ] {
        let plow = plow_with(filler(count));
        let client = plow.client();
        let history = Read::new(&client, WITHIN)
            .back_to(CHAT, "msg_cited")
            .await
            .unwrap();
        assert!(
            matches!(
                (&history, limited),
                (History::Exhausted, false) | (History::PageLimit, true)
            ),
            "{count}: {history:?}"
        );
        assert_eq!(pages(&plow).len(), requests, "{count}");
    }
}

#[tokio::test]
async fn every_request_of_a_read_shares_one_deadline() {
    let plow = plow_with(filler(150));
    let released = Arc::new(AtomicBool::new(false));
    plow.world.lock().unwrap().paused =
        Some((format!("/v1/chats/{CHAT}/messages"), released.clone()));
    let client = plow.client();
    let read = Read::new(&client, Duration::from_millis(500));
    read.line(AGENT).await.unwrap();
    read.chat(CHAT).await.unwrap();
    let late = read.back_to(CHAT, "msg_cited").await;
    released.store(true, Ordering::SeqCst);
    assert!(matches!(late, Err(Unread::Deadline)), "{late:?}");
    // Once it has passed, every request of the read fails at once.
    let late = read.chat(CHAT).await;
    assert!(matches!(late, Err(Unread::Deadline)), "{late:?}");
}

#[tokio::test]
async fn plows_refusals_are_typed_and_never_show_its_body_or_the_login() {
    let plow = plow_with(vec![message(
        CHAT,
        "msg_cited",
        member("Patrick", true),
        "the secret plan",
        1,
    )]);
    let client = plow.client();
    let read = Read::new(&client, WITHIN);
    let mut said = Vec::new();

    let missing = read.chat("cht_other").await.unwrap_err();
    assert!(matches!(missing, Unread::NotFound), "{missing:?}");
    said.push(missing);
    let missing = read.back_to("cht_other", "msg_cited").await.unwrap_err();
    assert!(matches!(missing, Unread::NotFound), "{missing:?}");
    said.push(missing);
    let missing = read.line("someone_else").await.unwrap_err();
    assert!(matches!(missing, Unread::NotFound), "{missing:?}");
    said.push(missing);

    plow.world.lock().unwrap().denied = Some(format!("/v1/chats/{CHAT}"));
    let denied = read.chat(CHAT).await.unwrap_err();
    assert!(matches!(denied, Unread::Denied), "{denied:?}");
    said.push(denied);
    plow.world.lock().unwrap().denied = Some(format!("/v1/chats/{CHAT}/messages"));
    let denied = read.back_to(CHAT, "msg_cited").await.unwrap_err();
    assert!(matches!(denied, Unread::Denied), "{denied:?}");
    said.push(denied);

    plow.world.lock().unwrap().broken = Some(format!("/v1/chats/{CHAT}/messages"));
    let broken = read.back_to(CHAT, "msg_cited").await.unwrap_err();
    let Unread::Failed(failure) = &broken else {
        panic!("{broken:?}")
    };
    assert_eq!(failure.code, "plow_error");
    said.push(broken);

    for unread in &said {
        for shown in [unread.to_string(), format!("{unread:?}")] {
            for secret in [PLOW_BODY, "secret plan", "made-up-login"] {
                assert!(!shown.contains(secret), "{shown}");
            }
        }
    }
    // The client logs nothing of what it read or was told.
    let logged = crate::log::captured().join("\n");
    for secret in [PLOW_BODY, "secret plan", "made-up-login"] {
        assert!(!logged.contains(secret), "{logged}");
    }
}

#[tokio::test]
async fn a_uid_with_more_than_letters_digits_and_dashes_is_never_asked() {
    let plow = plow_with(vec![]);
    let client = plow.client();
    let read = Read::new(&client, WITHIN);
    for uid in ["cht_dm/../../latch/peers/k", "cht_dm?x=1", "", "cht dm"] {
        assert!(
            matches!(read.chat(uid).await, Err(Unread::NotFound)),
            "{uid}"
        );
        assert!(
            matches!(read.back_to(uid, "msg_x").await, Err(Unread::NotFound)),
            "{uid}"
        );
        assert!(
            matches!(read.line(uid).await, Err(Unread::NotFound)),
            "{uid}"
        );
    }
    assert!(plow.seen.lock().unwrap().is_empty());
}
