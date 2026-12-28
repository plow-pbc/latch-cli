//! A chief can authorize one exact, finite payment on one host. The
//! approval supplies terms, never the authority to approve them.

use super::*;
use serde::Deserialize;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delegation {
    chief: String,
    sender: String,
    agent: String,
    host: String,
    page: String,
    purposes: Vec<String>,
    limit_usd_cents: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Terms {
    payee: String,
    purpose: String,
    usd_cents: u64,
    payments: u64,
}

fn refused() -> Failure {
    denied("payment_not_approved", "No verified, unused approval covers this payment. Stop and check the payment or cite the owner's own request.".into())
}

impl rules::Store {
    fn delegation(&self) -> Option<(Delegation, String)> {
        let read = |name: &str| {
            let path = self.dir().join(name);
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file()
                || meta.mode() & 0o077 != 0
                || meta.uid() != self.dir().metadata().ok()?.uid()
            {
                return None;
            }
            std::fs::read_to_string(path).ok()
        };
        let note = read("payments.json")?;
        let digest = rules::revision(&note);
        if read("payments.sha256")?.trim() != digest {
            return None;
        }
        let policy: Delegation = serde_json::from_str(&note).ok()?;
        let host = crate::state::StateDir {
            path: self.state.clone(),
        }
        .public_key()
        .ok()?;
        (policy.host == host.to_string() && self.chief()? == policy.chief)
            .then_some((policy, digest))
    }

    // Reserve the whole schedule before dispatch. Even a crash or an
    // unknown outcome cannot make the same server event spendable again.
    fn consume(&self, event: &str) -> std::io::Result<()> {
        let dir = self.dir();
        let path = dir.join(format!("paid-{}", rules::revision(event)));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?
            .sync_all()?;
        File::open(dir)?.sync_all()
    }
}

impl Gatekeeper {
    pub(super) async fn payment(
        &self,
        uid: &str,
        citation: &str,
        action: &RawValue,
        gate: &mut Value,
        rule: Option<&str>,
    ) -> Result<(), Failure> {
        let shown: Value = serde_json::from_str(action.get()).expect("serialized action");
        let intent = IntentRef::parse(citation)
            .filter(|i| !i.is_plow())
            .ok_or_else(refused)?;
        let (policy, digest) = self.store.delegation().ok_or_else(refused)?;
        if !policy.page.starts_with("https://")
            || policy.agent != uid
            || uid == policy.chief
            || shown["kind"] != "confirmed_step"
            || shown["page"]["url"] != policy.page
        {
            return Err(refused());
        }
        let read = || async {
            let agents = self.store.agents().map_err(|_| refused())?;
            let agent = agents.get(uid).ok_or_else(refused)?;
            if agent == &policy.sender
                || agents.get(&policy.chief) != Some(&policy.sender)
                || agents.values().filter(|s| **s == policy.sender).count() != 1
            {
                return Err(refused());
            }
            let thread = self
                .threads
                .read(&intent, agent)
                .await
                .map_err(|_| unavailable("thread_unreadable", "cannot verify the approval"))?
                .ok_or_else(refused)?;
            let age = Timestamp::now().as_second() - thread.cited.at.as_second();
            if !thread.shared
                || thread.closed
                || thread.sender_is_owner
                || unusable_history(&thread).is_some()
                || thread.swarm_sender.as_ref() != Some(&policy.sender)
                || !thread.later_owner.is_empty()
                || !(0..=WINDOW_S).contains(&age)
                || thread.event != intent.event
            {
                return Err(refused());
            }
            Ok(thread)
        };
        let thread = read().await?;
        let prefix = format!("latch pay {uid} {digest} ");
        let text = thread
            .cited
            .text
            .strip_prefix(&prefix)
            .ok_or_else(refused)?;
        let terms: Terms = serde_json::from_str(text).map_err(|_| refused())?;
        let total = terms
            .usd_cents
            .checked_mul(terms.payments)
            .ok_or_else(refused)?;
        if total == 0
            || total > policy.limit_usd_cents
            || terms.payee.trim().is_empty()
            || terms.purpose.trim().is_empty()
            || !policy.purposes.contains(&terms.purpose)
            || shown["payment"] != json!(terms)
        {
            return Err(refused());
        }
        gate["intent"] = json!(thread.key());
        gate["chief"] = json!(policy.chief);
        gate["delegation"] = json!(digest);
        gate["commitment_usd_cents"] = json!(total);
        let now = jiff::Zoned::now();
        let asked = Asked {
            action: &shown,
            rule,
            agent: true,
            relay: false,
            chat: Some(&thread),
        };
        let p = self
            .ask(
                &asked,
                now.timestamp(),
                &now.strftime("%a %Y-%m-%d %H:%M %Z").to_string(),
                action,
                gate,
            )
            .await?;
        verdict(p, CLEAR_P)?;
        let current = read().await?;
        if current.cited.text != thread.cited.text
            || current.key() != thread.key()
            || self
                .store
                .delegation()
                .is_none_or(|(_, revision)| revision != digest)
            || self
                .store
                .deny()
                .map_err(|_| refused())?
                .filter(|s| !s.trim().is_empty())
                .as_deref()
                != rule
        {
            return Err(refused());
        }
        self.store.consume(&thread.event).map_err(|_| refused())
    }
}
