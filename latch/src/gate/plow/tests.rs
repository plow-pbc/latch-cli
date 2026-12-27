use serde_json::{Value, json};

use super::*;
use crate::gate::fake::{LINE, agent_sender, member, message};

const CHAT: &str = "cht_group";

fn read(values: Vec<Value>) -> Vec<Message> {
    values
        .into_iter()
        .map(|m| serde_json::from_value(m).unwrap())
        .collect()
}

fn chat(members: &[Value]) -> Chat {
    serde_json::from_value(crate::gate::fake::chat(CHAT, LINE, members)).unwrap()
}

fn owner(uid: &str, text: &str, minutes_ago: i64) -> Value {
    message(CHAT, uid, member("Patrick", true), text, minutes_ago)
}

#[test]
fn others_are_labelled_by_who_they_are_to_the_chat() {
    let mut plow_said = message(CHAT, "msg_sys", Value::Null, "Dana joined", 1);
    plow_said["sender"] = json!({"type": "system", "name": "Plow"});
    let messages = read(vec![
        owner("msg_ask", "Book the table", 9),
        message(CHAT, "msg_me", agent_sender("self"), "Booking", 8),
        message(CHAT, "msg_max", agent_sender("peer"), "Max is in", 7),
        message(CHAT, "msg_dana", member("Dana", false), "Me too", 6),
        owner("msg_more", "for four", 5),
        plow_said,
    ]);
    let group = chat(&[member("Patrick", true), member("Dana", false)]);
    let thread = thread_of(&group, &messages);
    assert!(thread.sender_is_owner && !thread.is_owner_dm);
    assert_eq!(thread.cited.id.as_deref(), Some("msg_ask"));
    assert_eq!(thread.later_owner.len(), 1);
    let roles: Vec<&str> = thread.context.iter().map(|c| c.role.as_str()).collect();
    assert_eq!(
        roles,
        ["THIS AGENT", "ANOTHER AGENT", "SOMEONE ELSE (Dana)", "PLOW"]
    );
    assert!(thread.context.iter().all(|c| !c.pinned));
    assert!(thread.complete && thread.shared && !thread.closed && !thread.redacted);

    let dm = chat(&[member("Patrick", true)]);
    assert!(thread_of(&dm, &messages).is_owner_dm);
}

fn thread_of(chat: &Chat, messages: &[Message]) -> Thread {
    thread(chat, &[], messages, Timestamp::now())
}

/// Others' later messages are the past day's, newest 50; what an owner
/// message replies to is kept beside them whatever its age, once, and
/// labelled as before the cited message when it is.
#[test]
fn context_is_the_recent_window_plus_every_owner_reply_target() {
    let earlier = message(CHAT, "msg_offer", agent_sender("self"), "Book it?", 3000);
    let mut ask = owner("msg_ask", "Book the table", 2900);
    ask["reply_to"] = json!({"message": earlier.clone()});
    let stale = message(CHAT, "msg_stale", member("Dana", false), "old news", 2000);
    let mut values = vec![ask, stale.clone()];
    values.extend((0..60).map(|n| {
        message(
            CHAT,
            &format!("msg_{n}"),
            member("Dana", false),
            "hi",
            60 - n,
        )
    }));
    let mut yes = owner("msg_yes", "yes", 0);
    yes["reply_to"] = json!({"message": stale});
    let mut again = owner("msg_again", "and that", 0);
    again["reply_to"] = json!({"message": earlier});
    values.extend([yes, again]);
    let thread = thread_of(&chat(&[member("Patrick", true)]), &read(values));
    let ids: Vec<&str> = thread
        .context
        .iter()
        .map(|c| c.id.as_deref().unwrap())
        .collect();
    assert_eq!(ids.len(), 1 + 1 + 50);
    assert_eq!(&ids[..2], ["msg_offer", "msg_stale"]);
    assert_eq!(ids[2], "msg_10");
    assert_eq!(
        thread.context[0].role,
        "THIS AGENT, BEFORE THE CITED MESSAGE"
    );
    assert_eq!(thread.context[1].role, "SOMEONE ELSE (Dana)");
    assert!(thread.context[0].pinned && thread.context[1].pinned);
    assert!(!thread.context[2].pinned);
    assert_eq!(thread.cited.replies_to.as_deref(), Some("msg_offer"));
    assert_eq!(
        thread.later_owner[0].replies_to.as_deref(),
        Some("msg_stale")
    );
}

/// A reply to a photo answers the photo, not the text sent with it.
#[test]
fn a_reply_to_an_attachment_answers_that_attachment() {
    let mut offer = message(CHAT, "msg_offer", agent_sender("self"), "Send the menu?", 5);
    offer["attachments"] = json!([{"uid": "att_1", "part_index": 1, "filename": "menu.pdf"}]);
    let mut yes = owner("msg_yes", "yes", 1);
    yes["reply_to"] = json!({"part_index": 1, "message": offer.clone()});
    let mut also = owner("msg_also", "and this", 0);
    also["reply_to"] = json!({"part_index": 0, "message": offer});
    let thread = thread_of(&chat(&[member("Patrick", true)]), &read(vec![yes, also]));
    assert_eq!(thread.cited.replies_to.as_deref(), Some("msg_offer#1"));
    assert_eq!(
        thread.later_owner[0].replies_to.as_deref(),
        Some("msg_offer")
    );
    let shown: Vec<(&str, &str)> = thread
        .context
        .iter()
        .map(|c| (c.id.as_deref().unwrap(), c.text.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("msg_offer#1", "[an attachment: menu.pdf]"),
            ("msg_offer", "Send the menu?")
        ]
    );
    assert!(thread.context.iter().all(|c| c.pinned));
}

/// A message both just before the cited one and what it replies to is
/// shown once, as history has it: with its own reply link.
#[test]
fn a_reply_target_just_before_keeps_its_own_reply_link() {
    let offer = message(CHAT, "msg_offer", agent_sender("self"), "Book it?", 3);
    let mut yes = owner("msg_yes", "yes", 2);
    // Plow embeds a reply target without its own reply link.
    let mut that = owner("msg_that", "do that", 1);
    that["reply_to"] = json!({"part_index": null, "message": yes.clone()});
    yes["reply_to"] = json!({"part_index": null, "message": offer.clone()});
    let thread = thread(
        &chat(&[member("Patrick", true)]),
        &read(vec![offer, yes]),
        &read(vec![that]),
        Timestamp::now(),
    );
    let shown: Vec<(&str, Option<&str>)> = thread
        .context
        .iter()
        .map(|c| (c.id.as_deref().unwrap(), c.replies_to.as_deref()))
        .collect();
    assert_eq!(shown, [("msg_offer", None), ("msg_yes", Some("msg_offer"))]);
}

/// Messages sent at the same moment keep the order Plow gives them.
#[test]
fn messages_sent_at_the_same_moment_keep_plows_order() {
    let at = "2026-12-09T12:00:00Z";
    let mut first = message(CHAT, "msg_z", agent_sender("self"), "Book it for 7?", 2);
    let mut second = message(CHAT, "msg_a", agent_sender("self"), "Or for 8?", 2);
    first["created_at"] = json!(at);
    second["created_at"] = json!(at);
    let mut yes = owner("msg_yes", "yes", 1);
    yes["created_at"] = json!("2026-12-09T12:01:00Z");
    let now: Timestamp = "2026-12-09T12:02:00Z".parse().unwrap();
    let thread = thread(
        &chat(&[member("Patrick", true)]),
        &read(vec![first, second]),
        &read(vec![yes]),
        now,
    );
    let ids: Vec<&str> = thread
        .context
        .iter()
        .map(|c| c.id.as_deref().unwrap())
        .collect();
    assert_eq!(ids, ["msg_z", "msg_a"]);
}

#[test]
fn an_older_citation_keeps_the_offer_and_intervening_limits() {
    let dana = member("Dana", false);
    let group = chat(&[member("Patrick", true), dana.clone()]);
    let old = message(CHAT, "msg_old", agent_sender("peer"), "Other offer", 4000);
    let offer = message(CHAT, "msg_offer", dana.clone(), "$80? abc123", 3999);
    let mut yes = owner("msg_yes", "Go ahead", 3900);
    let exchange =
        |before, cited| thread(&group, &read(before), &read(vec![cited]), Timestamp::now());
    let nearby = vec![
        old.clone(),
        offer.clone(),
        message(CHAT, "msg_more", dana, "On Friday", 3998),
        message(CHAT, "msg_ack", agent_sender("self"), "Checking", 3997),
    ];
    let got = exchange(nearby.clone(), yes.clone());
    assert_eq!(got.context.len(), 3);
    let first = &got.context[0];
    assert!(first.pinned && first.text.contains("$80") && !first.text.contains("123"));
    assert!(got.cited.replies_to.is_none());

    let mut before = vec![old.clone(), offer];
    before.extend((1..=3).map(|i| owner(&format!("msg_{i}"), "Up to $50", 3999 - i)));
    let got = exchange(before, yes.clone());
    assert!(got.proposal_id.is_none());
    assert_eq!(got.context.len(), 5);
    assert!(got.context[0].pinned && got.context[1].pinned);
    assert_eq!(got.context[1].id.as_deref(), Some("msg_offer"));
    assert!(
        got.context[2..]
            .iter()
            .all(|c| c.pinned && c.role == "THE OWNER, LIMITS ONLY" && c.text == "Up to $50")
    );

    yes["reply_to"] = json!({"message": old});
    let got = exchange(nearby, yes);
    assert_eq!(got.context.len(), 1);
    assert_eq!(got.context[0].text, "Other offer");
    assert!(got.proposal_id.is_none());
}

#[test]
fn only_an_agent_for_the_owner_can_supply_an_agent_proposal() {
    let group = chat(&[member("Patrick", true), member("Dana", false)]);
    let yes = owner("msg_yes", "OK", 1);
    for (uid, eligible) in [("cpt_dana", false), ("cpt_patrick", true)] {
        let mut peer = agent_sender("peer");
        peer["represents_participant_uid"] = json!(uid);
        let offer = message(CHAT, "msg_offer", peer, "Pay Bob?", 3);
        let before = read(vec![offer.clone()]);
        let mut linked = yes.clone();
        linked["reply_to"] = json!({"message": offer});
        for citation in [yes.clone(), linked] {
            let got = thread(&group, &before, &read(vec![citation]), Timestamp::now());
            assert_eq!(got.proposal_id.is_some(), eligible);
        }
    }
}
