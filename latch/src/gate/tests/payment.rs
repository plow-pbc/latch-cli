use super::*;

const INTENT: &str = "chief:!dm:test/$asked";
const PAGE: &str = "https://payments.example/review";

fn fixture(count: u64, cents: u64, sender: &str) -> (Host, Value) {
    let terms = json!({"payee":"vendor-12","purpose":"repair","usd_cents":cents,"payments":count});
    let (dir, device) = crate::state::logged_in_device();
    let mut thread = fake::payment(&device, PAGE, &terms);
    thread.swarm_sender = Some(sender.into());
    let threads = Arc::new(Threads {
        read: Ok(Some(thread)),
        reads: Mutex::new(vec![]),
    });
    let judge = Judge::new(|_| Some(NOTHING));
    let keeper = Gatekeeper::new(judge.clone(), Box::new(threads.clone()), dir.path());
    let action = json!({"kind":"confirmed_step","page":{"url":PAGE},"payment":terms});
    (
        Host {
            dir,
            keeper,
            judge,
            threads,
        },
        action,
    )
}

#[tokio::test]
async fn chief_payment_reserves_the_entire_commitment_once() {
    let (h, a) = fixture(5, 10000, "@chief:test");
    let (first, second) = tokio::join!(h.agent(Some(INTENT), a.clone()), h.agent(Some(INTENT), a));
    assert_ne!(first.verdict.is_ok(), second.verdict.is_ok());
    for (n, cents) in [(1, 50001), (6, 10000), (0, 8000), (2, u64::MAX)] {
        let (h, a) = fixture(n, cents, "@chief:test");
        assert!(h.agent(Some(INTENT), a).await.verdict.is_err());
    }
}

#[tokio::test]
async fn chief_payment_requires_the_verified_sender_review_and_exact_transfer() {
    let (h, a) = fixture(1, 8000, "@other:test");
    assert!(h.agent(Some(INTENT), a).await.verdict.is_err());
    let (h, a) = fixture(1, 8000, "@chief:test");
    for (key, other) in [
        ("payee", json!("vendor-13")),
        ("purpose", json!("rent")),
        ("usd_cents", json!(8001)),
        ("payments", json!(2)),
    ] {
        let mut changed = a.clone();
        changed["payment"][key] = other;
        assert!(h.agent(Some(INTENT), changed).await.verdict.is_err());
    }
    let mut elsewhere = a.clone();
    elsewhere["page"]["url"] = json!("https://payments.example/other");
    assert!(h.agent(Some(INTENT), elsewhere).await.verdict.is_err());
    assert!(
        h.agent(Some("chief:cht_dm/msg_ask"), a.clone())
            .await
            .verdict
            .is_err()
    );
    assert!(h.agent(Some(INTENT), send_mail()).await.verdict.is_err());
    let path = h.dir.path().join("gatekeeper/payments.json");
    let edited = std::fs::read_to_string(&path)
        .unwrap()
        .replace("50000", "50001");
    std::fs::write(path, edited).unwrap();
    assert!(h.agent(Some(INTENT), a).await.verdict.is_err());
    assert_eq!(h.judge.calls(), 0);
}

#[tokio::test]
async fn chief_payment_does_not_override_the_device_rule_or_a_stop() {
    let (mut h, a) = fixture(1, 8000, "@chief:test");
    h.deny("No repairs");
    h.keeper.provider = Judge::new(|_| Some((1.0, 0.0, 0.0)));
    assert_eq!(
        reason(&h.agent(Some(INTENT), a.clone()).await),
        "denied_by_rule"
    );
    h.keeper.provider = h.judge.clone();
    let mut stopped = h.threads.read.clone().unwrap().unwrap();
    stopped.later_owner.push(said("Stop"));
    h.keeper.threads = Box::new(fake::Reader(Ok(Some(stopped))));
    assert!(h.agent(Some(INTENT), a.clone()).await.verdict.is_err());
    h.keeper.threads = Box::new(h.threads.clone());
    assert!(h.agent(Some(INTENT), a).await.verdict.is_ok());
}
