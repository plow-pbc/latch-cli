//! `latch agents`: the account's agents, for their owner. Without a
//! subcommand, the list as Plow gives it; with `--host`, each agent's
//! standing on that host as its `rules show` says: the Swarm account it is
//! mapped to there, and whether the host refuses it `exec`. The standing
//! comes from `rules show`, on this machine's state or from the host named,
//! never from anywhere else. `map` maps an agent on a host (`gate::client`).
//!
//! `show`, `catalog`, `lines`, `new`, `move` and `remove` read and change
//! the account through Plow, which runs and assigns everything: latch never
//! waits for a cloud agent to start, never picks a line itself and never
//! resends a change whose answer was lost.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{AgentsAction, AgentsArgs, NewAgentArgs};
use crate::dial::{self, ANSWER_WITHIN};
use crate::failure::{Failure, code};
use crate::hosts;
use crate::login;
use crate::plow::{ListedAgent, Plow, PlowLine};
use crate::state::StateDir;
use crate::term;
use crate::wire::Request;

#[derive(Serialize)]
pub struct AgentsOutput {
    /// The host `--host` named, or `null` without it.
    pub host: Option<HostShown>,
    pub agents: Vec<AgentShown>,
}

#[derive(Serialize)]
pub struct HostShown {
    pub name: String,
    pub online: bool,
}

#[derive(Serialize)]
pub struct AgentShown {
    pub uid: String,
    pub name: String,
    /// `cloud` (Plow runs it) or `own` (its owner does).
    pub kind: &'static str,
    /// Plow's catalog id for a cloud agent (`exe:SLUG`).
    pub cloud_kind: Option<String>,
    pub line: LineShown,
    pub created_at: String,
    /// A cloud agent's phase, as Plow says it; `null` for an own agent.
    pub status: Option<String>,
    pub failure_code: Option<String>,
    /// When its credential was last used: not proof it is running now.
    pub last_seen_at: Option<String>,
    /// On the `--host` host; `null` without it.
    pub standing: Option<Standing>,
}

#[derive(Serialize)]
pub struct LineShown {
    pub number: String,
    pub name: Option<String>,
    /// Its persona's contact card, for `agents card`.
    pub card_url: Option<String>,
}

#[derive(Serialize)]
pub struct Standing {
    /// The Swarm account the host's gatekeeper takes its citations from;
    /// `null` when it has none there.
    pub swarm_id: Option<String>,
    /// `null` when the host cannot tell (its saved flags are unreadable).
    pub exec_blocked: Option<bool>,
}

pub async fn run(state: &StateDir, args: AgentsArgs) -> Result<Value, Failure> {
    let config = state.require_login()?;
    if config.peer.kind != "device" {
        let message = "agents are managed by their owner, from the owner's own machines";
        return Err(Failure::new(code::owner_only, message.into()));
    }
    let plow = Plow::from_state(state)?;
    managed(state, &plow, &config.api_url, args)
        .await
        .map_err(|mut failure| {
            if failure.code == "plow_denied" {
                failure.next = Some("Use an owner login that can manage agents on Plow.".into());
            }
            failure
        })
}

async fn managed(
    state: &StateDir,
    plow: &Plow,
    api_url: &str,
    args: AgentsArgs,
) -> Result<Value, Failure> {
    Ok(match args.action {
        // Plain strings and lists, so this cannot fail.
        None => serde_json::to_value(list(state, plow, args.host).await?).expect("serializes"),
        Some(AgentsAction::Show { agent }) => {
            let agent = resolve(plow, &agent).await?;
            json!({"agent": agent_shown(agent, None)})
        }
        Some(AgentsAction::Map {
            agent,
            swarm_id,
            host,
        }) => crate::gate::client::map_agent(state, host, &agent, &swarm_id).await?,
        Some(AgentsAction::Catalog) => catalog(plow).await?,
        Some(AgentsAction::StartByText) => start_by_text(api_url).await?,
        Some(AgentsAction::Lines) => lines(plow).await?,
        Some(AgentsAction::New(args)) => new(plow, api_url, args).await?,
        Some(AgentsAction::Card { agent, output }) => card(plow, api_url, &agent, &output).await?,
        Some(AgentsAction::Move { agent, line }) => move_to(plow, &agent, &line).await?,
        Some(AgentsAction::Remove { agent, line, yes }) => {
            let agent = match (agent, line) {
                (Some(named), _) => resolve(plow, &named).await?,
                (None, Some(line)) => on_line(plow, &line).await?,
                (None, None) => unreachable!("clap requires an agent or --line"),
            };
            remove(plow, agent, yes).await?
        }
    })
}

async fn list(
    state: &StateDir,
    plow: &Plow,
    host: Option<String>,
) -> Result<AgentsOutput, Failure> {
    let listed: Vec<ListedAgent> = plow.agent_list().await?;
    let (host, rules) = match host {
        None => (None, None),
        Some(name) => {
            let (host, rules) = rules_on(state, plow, name).await?;
            (Some(host), Some(rules))
        }
    };
    let rules = match (&host, rules) {
        (Some(host), Some(rules)) => Some(HostRules::read(&host.name, rules)?),
        _ => None,
    };
    let agents = listed
        .into_iter()
        .map(|agent| {
            let standing = rules.as_ref().map(|rules| rules.standing(&agent.uid));
            agent_shown(agent, standing)
        })
        .collect();
    Ok(AgentsOutput { host, agents })
}

/// The host `name` names and its rules, as `rules show` reads them there.
async fn rules_on(
    state: &StateDir,
    plow: &Plow,
    name: String,
) -> Result<(HostShown, Value), Failure> {
    let show = json!({"command": "show"});
    if hosts::local_target(state, Some(&name))? {
        let config = state.require_config()?;
        // The same read `rules show` makes, but a list is not a command on
        // the rules, so it is not audited.
        let done =
            crate::gate::owner::run(&state.path, plow, &config.peer.name, "device", &show).await;
        let rules = done.response.into_result()?;
        let online = crate::status::local(state)?.this_machine.hosting.ready;
        // Named as Plow lists it, not as asked (`default`).
        let name = config.peer.name.clone();
        return Ok((HostShown { name, online }, rules));
    }
    let host = hosts::resolve(state, Some(name)).await?;
    let request = Request {
        op: "rules".to_string(),
        args: show,
        intent: None,
    };
    // Answering at all is what online means here: an offline host fails.
    let rules = dial::call(state, &host, &request, ANSWER_WITHIN).await?;
    let host = HostShown {
        name: host.name,
        online: true,
    };
    Ok((host, rules))
}

/// What a host's `rules show` answer says about each agent's standing,
/// read strictly: an answer without a readable `deny_exec` is an error, and
/// only the host's own `null` (it cannot tell) leaves `exec_blocked` unknown.
#[derive(Debug, PartialEq)]
struct HostRules {
    /// Each agent's Swarm account there, by uid.
    mapped: BTreeMap<String, String>,
    deny_exec: Option<DenyExecRead>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct DenyExecRead {
    every_agent: bool,
    agent_uids: Vec<String>,
}

#[derive(Deserialize)]
struct RulesRead {
    agents: BTreeMap<String, String>,
}

impl HostRules {
    fn read(host: &str, rules: Value) -> Result<HostRules, Failure> {
        let unreadable = |what: &str| {
            let message = format!(
                "{host}'s rules answer has no readable {what}, so its agents' standing is \
                 unknown; it may run an older latch: `latch update` there"
            );
            Failure::new(code::bad_host_answer, message)
        };
        let deny_exec = match rules.get("deny_exec") {
            None => return Err(unreadable("deny_exec")),
            Some(Value::Null) => None,
            Some(deny) => {
                Some(serde_json::from_value(deny.clone()).map_err(|_| unreadable("deny_exec"))?)
            }
        };
        let read: RulesRead = serde_json::from_value(rules).map_err(|_| unreadable("agents"))?;
        Ok(HostRules {
            mapped: read.agents,
            deny_exec,
        })
    }

    fn standing(&self, uid: &str) -> Standing {
        Standing {
            swarm_id: self.mapped.get(uid).cloned(),
            exec_blocked: self.deny_exec.as_ref().map(|deny| {
                deny.every_agent || deny.agent_uids.iter().any(|blocked| blocked == uid)
            }),
        }
    }
}

fn agent_shown(agent: ListedAgent, standing: Option<Standing>) -> AgentShown {
    let own = agent.provider == "self_hosted";
    AgentShown {
        uid: agent.uid,
        name: agent.name,
        kind: if own { "own" } else { "cloud" },
        cloud_kind: (!own).then_some(agent.provider),
        line: LineShown {
            number: agent.line.provider_key,
            name: agent.line.display_name,
            card_url: agent.line.card_url,
        },
        created_at: agent.created_at,
        status: agent.status,
        failure_code: agent.failure_code,
        last_seen_at: agent
            .credential
            .and_then(|credential| credential.last_seen_at),
        standing,
    }
}

/// The agent `named` names: a 32-hex uid is that agent's; anything else is
/// an exact name, which must be one agent's.
pub(crate) async fn resolve(plow: &Plow, named: &str) -> Result<ListedAgent, Failure> {
    let agents: Vec<ListedAgent> = plow.agent_list().await?;
    let is_uid = named.len() == 32 && named.bytes().all(|b| b.is_ascii_hexdigit());
    let found = agents
        .into_iter()
        .filter(|agent| {
            if is_uid {
                agent.uid == named
            } else {
                agent.name == named
            }
        })
        .collect();
    the_one(
        found,
        format!("no agent in this account is called {named:?}"),
        |n| format!("{n} agents are called {named:?}: name one by its uid"),
        None,
    )
}

/// The account's agent on the line `named` names, whatever its status: Plow
/// keeps at most one undeleted agent per owner and line, so more is
/// refused rather than chosen between.
async fn on_line(plow: &Plow, named: &str) -> Result<ListedAgent, Failure> {
    let line = line_named(plow, named).await?;
    let agents: Vec<ListedAgent> = plow.agent_list().await?;
    let found = agents
        .into_iter()
        .filter(|agent| agent.line.uid == line.uid)
        .collect();
    let number = line.provider_key;
    the_one(
        found,
        format!("no agent in this account is on line {number}"),
        |n| format!("{n} agents in this account are on line {number}: name one by its uid"),
        Some("latch agents"),
    )
}

/// The one agent `found`, else `none` or `many` (with `many_next`) as the
/// failure, naming the candidates.
fn the_one(
    mut found: Vec<ListedAgent>,
    none: String,
    many: impl FnOnce(usize) -> String,
    many_next: Option<&str>,
) -> Result<ListedAgent, Failure> {
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => {
            let mut failure = Failure::new(code::no_such_agent, none);
            failure.next = Some("latch agents".into());
            Err(failure)
        }
        n => {
            let mut failure = Failure::new(code::ambiguous_agent, many(n));
            failure.next = many_next.map(Into::into);
            let agents: Vec<Value> = found
                .iter()
                .map(|agent| json!({"uid": agent.uid, "name": agent.name}))
                .collect();
            failure.details = json!({"agents": agents});
            Err(failure)
        }
    }
}

/// The kinds of cloud agent Plow offers.
async fn catalog(plow: &Plow) -> Result<Value, Failure> {
    let kinds: Vec<Value> = plow
        .agent_kinds()
        .await?
        .into_iter()
        .filter(|kind| kind.id != OWN)
        .map(|kind| json!({"id": kind.id, "name": kind.name}))
        .collect();
    Ok(json!({"kinds": kinds}))
}

/// What to text Plow's managed number to start each kind of cloud agent:
/// the kind's first phrase, which Plow's own pages offer too, ready for a
/// phone's camera (`smsto`) and for Messages on a Mac (`sms_link`).
async fn start_by_text(api_url: &str) -> Result<Value, Failure> {
    // Public, so it's asked without the owner's credential.
    let signup = Plow::anonymous(api_url)?.signup().await?;
    let number = signup.managed_phone;
    let kinds: Vec<Value> = signup
        .providers
        .into_iter()
        .filter_map(|kind| {
            let phrase = kind.phrases.into_iter().next()?;
            Some(json!({"id": kind.id, "name": kind.name,
                        "smsto": login::smsto(&number, &phrase),
                        "sms_link": login::sms_link(&number, &phrase), "phrase": phrase}))
        })
        .collect();
    Ok(json!({"number": number, "default": signup.default_provider, "kinds": kinds}))
}

/// Saves the contact card of `named`'s line to `output`, fetched from
/// where Plow says it is without the owner's credential: it is public.
async fn card(plow: &Plow, api_url: &str, named: &str, output: &Path) -> Result<Value, Failure> {
    let agent = resolve(plow, named).await?;
    let Some(url) = agent.line.card_url else {
        let message = format!("{}'s line has no contact card", agent.name);
        return Err(Failure::new(code::no_card, message));
    };
    let vcard = Plow::anonymous(api_url)?.fetch(&url).await?;
    crate::transfer::save(output, &vcard).await?;
    Ok(json!({"agent": agent.uid, "card_url": url, "path": output, "size": vcard.len()}))
}

/// Plow's provider id for an agent its owner runs.
const OWN: &str = "self_hosted";

/// Plow's phone lines: the ones an agent can answer on, free or held.
async fn lines(plow: &Plow) -> Result<Value, Failure> {
    let lines: Vec<Value> = plow
        .lines()
        .await?
        .into_iter()
        .filter(|line| line.provider_type == "imessage")
        .map(|line| {
            json!({"uid": line.uid, "number": line.provider_key, "name": line.display_name,
                   "available": line.available, "agent_uid": line.agent_uid})
        })
        .collect();
    Ok(json!({"lines": lines}))
}

/// What `agents new` makes: a cloud agent of a catalog kind, a cloud agent
/// from a public image, or an agent its owner runs.
enum Target {
    Cloud(String),
    Image(String),
    Own,
}

/// Creates an agent on `line`: run by Plow (a catalog kind, or a public
/// image Plow checks) or by its owner, whose credential goes to
/// `credential_file`, a new private environment file reserved before Plow
/// is asked, so a credential is never left with nowhere to go. The file's
/// `PLOW_API_BASE` is `agent_api_url`, else the login's own. Returns at once,
/// with what became of `greeting`.
async fn new(plow: &Plow, api_url: &str, args: NewAgentArgs) -> Result<Value, Failure> {
    let NewAgentArgs {
        cloud,
        image,
        credential_file,
        agent_api_url,
        name,
        line,
        greeting,
        idempotency_key,
        ..
    } = args;
    let target = match (cloud, image) {
        (Some(kind), _) => Target::Cloud(kind),
        (None, Some(image)) => Target::Image(image),
        (None, None) => Target::Own,
    };
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        let message = "an agent's name must have text and no control characters";
        return Err(Failure::new(code::bad_name, message.into()));
    }
    if credential_file.as_deref() == Some(Path::new("-")) {
        let message = "an agent's credential is never printed: give --credential-file a file";
        return Err(Failure::new(code::usage, message.into()));
    }
    let from_flag = agent_api_url.is_some();
    let agent_api_url = match agent_api_url {
        Some(url) => url.strip_suffix('/').unwrap_or(&url).to_string(),
        None => api_url.to_string(),
    };
    // Written unquoted and read by `. FILE` in a shell, so only characters
    // a shell takes literally.
    let literal = |c: char| c.is_ascii_alphanumeric() || ":/.-_%[]".contains(c);
    if credential_file.is_some() && !agent_api_url.chars().all(literal) {
        let message = if from_flag {
            "--agent-api-url allows only ASCII letters and digits, plus : / . - _ % [ ]".to_string()
        } else {
            format!(
                "the Plow address you're logged in to ({agent_api_url}) has characters the \
                 credential file can't use: give --agent-api-url an address with only ASCII \
                 letters and digits, plus : / . - _ % [ ]"
            )
        };
        return Err(Failure::new(code::usage, message));
    }
    let provider = match &target {
        Target::Cloud(kind) => {
            let kinds = plow.agent_kinds().await?;
            if kind == OWN || !kinds.iter().any(|known| &known.id == kind) {
                let message = format!("Plow offers no cloud agent {kind:?}");
                let mut failure = Failure::new(code::unknown_cloud_kind, message);
                failure.next = Some("latch agents catalog".into());
                return Err(failure);
            }
            kind.clone()
        }
        Target::Image(image) => format!("exe:{image}"),
        Target::Own => OWN.to_string(),
    };
    let line_uid = line_named(plow, &line).await?.uid;
    let reserved = match &credential_file {
        Some(path) => Some(CredentialFile::reserve(path)?),
        None => None,
    };
    let created = match plow
        .create_agent(
            &line_uid,
            name,
            &provider,
            greeting.as_deref(),
            idempotency_key.as_deref(),
        )
        .await
    {
        Ok(created) => created,
        Err(failure) => {
            if let Some(reserved) = reserved {
                reserved.abandon();
            }
            return Err(not_created(
                failure,
                &line,
                matches!(target, Target::Image(_)),
                idempotency_key.is_some(),
            ));
        }
    };
    let uid = created.agent.uid.clone();
    let credential_file = match reserved {
        Some(reserved) => Some(
            reserved
                .keep(&agent_api_url, created.token.as_deref(), &uid)
                .map_err(|mut failure| {
                    // Plow answers a keyed create again with a fresh
                    // credential while the lost one is unused.
                    failure.next = Some(match idempotency_key {
                        Some(_) => AGAIN.into(),
                        None => format!("latch agents remove {uid}").into(),
                    });
                    failure
                })?,
        ),
        None => None,
    };
    let own = credential_file.is_some();
    let mut shown = json!({
        "agent": agent_shown(created.agent, None),
        "credential_file": credential_file,
        "api_url": own.then_some(agent_api_url),
        "greeting": created.greeting,
    });
    if own {
        shown["next"] = json!(OWN_NEXT);
    }
    Ok(shown)
}

/// How an own agent starts answering texts, as Claude Code on this computer.
const OWN_NEXT: &str = "To run it in Claude Code on this Mac, follow \"Run your agent on your \
    Mac\" in https://github.com/plow-pbc/latch-cli/blob/main/docs/GETTING-STARTED.md: the agent's \
    folder holds its credential at .plow/agent.env (~/Plow/agents/NAME/.plow/agent.env), and \
    `claude` started in that folder is the agent. It receives texts only there";

/// The phone line `named` names, as `lines` lists it: by its uid, or its
/// number.
async fn line_named(plow: &Plow, named: &str) -> Result<PlowLine, Failure> {
    let lines = plow.lines().await?;
    match lines.into_iter().find(|line| {
        line.provider_type == "imessage" && (line.uid == named || line.provider_key == named)
    }) {
        Some(line) => Ok(line),
        None => {
            let message = format!("Plow has no phone line {named:?}");
            let mut failure = Failure::new(code::no_such_line, message);
            failure.next = Some("latch agents lines".into());
            Err(failure)
        }
    }
}

/// The way on for a keyed create whose answer or credential was lost.
const AGAIN: &str = "run the same command again, with its --idempotency-key, within 24 hours (with a new --credential-file if that one now exists)";

/// Why Plow made no agent, or that it may have made one.
fn not_created(failure: Failure, line: &str, image: bool, keyed: bool) -> Failure {
    let lines = || Some("latch agents lines".to_string());
    let (refused, message, next) = match (
        failure.code.as_str(),
        failure.plow.as_ref().and_then(|plow| plow.code.as_deref()),
    ) {
        // On a create, Plow's only answer of this kind is its 400 for a
        // provider it can't use.
        ("plow_rejected", _) if image => (
            code::bad_image,
            "Plow couldn't use that image. Give --image a public image in the form REGISTRY/PATH@sha256:DIGEST, with 64 lowercase hex characters in DIGEST".to_string(),
            Some("latch help agents new --examples".to_string()),
        ),
        ("conflict", Some("AGENT_EXISTS")) => (
            code::line_taken,
            format!("line {line} already has an agent; pick a free one"),
            lines(),
        ),
        ("conflict", Some("LINE_RESTRICTED")) => (
            code::line_restricted,
            format!("line {line} can't send right now; pick another"),
            lines(),
        ),
        ("conflict", Some("TEXT_HANDLE_REQUIRED")) => (
            code::no_text_handle,
            "your account has no phone number or Apple ID for the greeting to go to; link one, or leave out --greeting".to_string(),
            None,
        ),
        // The key's first create is still greeting: the same command, key
        // and all, answers once it has.
        ("conflict", Some("IDEMPOTENCY_KEY_USED")) => (
            code::conflict,
            "this --idempotency-key already made an agent, and it can't be made again".to_string(),
            Some("latch agents".to_string()),
        ),
        ("invalid_request", Some("IDEMPOTENCY_KEY_MISMATCH")) => (
            code::conflict,
            "this --idempotency-key was used with a different create; repeat that one exactly, or use a new key".to_string(),
            None,
        ),
        ("conflict", Some("IDEMPOTENCY_KEY_IN_FLIGHT")) => (
            code::create_in_flight,
            "Plow is still finishing the create this key made; run the same command again in a moment".to_string(),
            None,
        ),
        (code, _) if lost(code) => (
            code::outcome_unknown,
            "Plow may or may not have created the agent: its answer was lost; look before trying again".to_string(),
            Some(if keyed { AGAIN } else { "latch agents" }.to_string()),
        ),
        _ => return failure,
    };
    let mut failure = Failure::new(refused, message);
    failure.next = next.map(Into::into);
    failure
}

/// A failure after the request may have reached Plow: it may have done it.
fn lost(code: &str) -> bool {
    matches!(code, "plow_unreachable" | "plow_error")
}

/// Moves `named` to the phone line `line` names. Moving it to the line it is
/// on changes no line: Plow restarts a cloud agent there, which is how a move
/// whose restart failed is finished.
async fn move_to(plow: &Plow, named: &str, line: &str) -> Result<Value, Failure> {
    let agent = resolve(plow, named).await?;
    let to = line_named(plow, line).await?;
    let name = agent.name.clone();
    let previous_line = LineShown {
        number: agent.line.provider_key,
        name: agent.line.display_name,
        card_url: agent.line.card_url,
    };
    let changed = to.provider_key != previous_line.number;
    let moved = plow
        .move_agent(&agent.uid, &to.uid)
        .await
        .map_err(|failure| move_refused(failure, &name, &agent.uid, &to))?;
    let mut shown = json!({"agent": agent_shown(moved, None), "previous_line": previous_line});
    // On a new line the agent has no chat yet, and Plow lets it start none:
    // the owner's first text there opens it.
    if changed {
        shown["next"] = json!(format!(
            "Text {} to start your chat with {name}; it can't text you until you do",
            to.provider_key
        ));
    }
    Ok(shown)
}

/// Why Plow didn't move the agent, or that it may have.
fn move_refused(failure: Failure, name: &str, uid: &str, to: &PlowLine) -> Failure {
    let number = &to.provider_key;
    let lines = || Some("latch agents lines".to_string());
    let show = || Some(format!("latch agents show {uid}"));
    let (refused, message, next) = match (
        failure.code.as_str(),
        failure.plow.as_ref().and_then(|plow| plow.code.as_deref()),
    ) {
        ("conflict", Some("CHAT_SET_CONFLICT")) => (
            code::line_taken,
            format!("line {number} already has one of your agents; choose another line"),
            lines(),
        ),
        ("conflict", Some("LINE_HAS_CHAT")) => (
            code::line_has_chat,
            format!(
                "you already have an open chat on {number} or its email address; choose another line"
            ),
            lines(),
        ),
        // Plow's 404 doesn't say which of the two it couldn't find, and
        // `CHAT_DELETED` is the line going while Plow moved the agent.
        ("not_found", _) | ("conflict", Some("CHAT_DELETED")) => (
            code::not_found,
            format!("Plow could not find {name} or the destination phone line {number}"),
            show(),
        ),
        ("conflict", Some("PROVISION_IN_FLIGHT")) => (
            code::agent_not_running,
            format!("Plow can't move {name} while it is still being set up"),
            show(),
        ),
        ("conflict", Some("AGENT_FAILED")) => (
            code::agent_not_running,
            format!("Plow can't move {name}: it failed to start"),
            show(),
        ),
        ("conflict", Some("PENDING_TEARDOWN")) => (
            code::agent_not_running,
            format!("Plow can't move {name}: its removal hasn't finished"),
            show(),
        ),
        (code, _) if lost(code) => (
            code::outcome_unknown,
            format!(
                "Latch couldn't confirm whether the move to {number} completed. Retrying can \
                 restart a cloud agent again and interrupt its work. If it moved, text {number} \
                 to start your chat with it"
            ),
            Some(format!("latch agents move {uid} --line {}", to.uid)),
        ),
        _ => return failure,
    };
    let mut failure = Failure::new(refused, message);
    failure.next = next.map(Into::into);
    failure
}

/// What removing an agent does, and for an own agent what it leaves
/// running: the Claude Code session in `folder`, when plow setup made one.
fn removal_detail(own: bool, folder: Option<&Path>) -> String {
    let program = match (own, folder) {
        (false, _) => String::new(),
        (true, Some(folder)) => format!(
            " A Claude Code session that plow setup started for it keeps running; to stop it, \
             run: cd {} && kitchen close",
            login::shell_quoted(&folder.display().to_string())
        ),
        (true, None) => " The program you run for it keeps running until you stop it.".into(),
    };
    format!(
        "Its credential stops working at once, its line is freed and its chats are closed.{program}"
    )
}

/// The folder under `agents` (plow setup's `~/Plow/agents`) whose
/// `.plow/agent.env` notes `uid`, read for that note alone, and which holds
/// the `.kitchen.json` setup writes: an agent run by `claude` started there
/// by hand has the credential but no kitchen to close.
fn session_folder(agents: &Path, uid: &str) -> Option<PathBuf> {
    std::fs::read_dir(agents).ok()?.flatten().find_map(|entry| {
        if !entry.path().join(".kitchen.json").is_file() {
            return None;
        }
        let env = std::fs::read_to_string(entry.path().join(".plow/agent.env")).ok()?;
        env.lines()
            .any(|line| line.strip_prefix("# plow-agent-uid: ").map(str::trim) == Some(uid))
            .then(|| entry.path())
    })
}

/// Removes `agent`, once its owner says so.
async fn remove(plow: &Plow, agent: ListedAgent, yes: bool) -> Result<Value, Failure> {
    let own = agent.provider == OWN;
    let what = format!("{} ({})", agent.name, agent.line.provider_key);
    if !yes {
        if !term::interactive() {
            let message = format!("removing {what} signs it out of Plow");
            let mut failure = Failure::new(code::confirmation_required, message);
            // By uid, the one agent asked about, whichever way it was named.
            failure.next = Some(format!("latch agents remove {} --yes", agent.uid).into());
            return Err(failure);
        }
        let folder = std::env::home_dir()
            .and_then(|home| session_folder(&home.join("Plow/agents"), &agent.uid));
        let question = format!("Remove {what}? {}", removal_detail(own, folder.as_deref()));
        if !term::confirm(&question) {
            let message = format!("kept {what}");
            return Err(Failure::new(code::not_removed, message));
        }
    }
    let uid = agent.uid.clone();
    match plow.delete_agent(&uid).await {
        Ok(removed) => Ok(json!({"removed": agent_shown(removed, None)})),
        Err(failure) if lost(&failure.code) => {
            let message = format!(
                "Plow may or may not have removed {what}: its answer was lost; look before trying again"
            );
            let mut failure = Failure::new(code::outcome_unknown, message);
            failure.next = Some(format!("latch agents show {uid}").into());
            Err(failure)
        }
        Err(failure) => Err(failure),
    }
}

/// An own agent's credential file, reserved before the agent is made: a new
/// private file beside it, written once Plow answers and linked into place,
/// so the file appears whole or not at all, and never over another.
struct CredentialFile {
    path: PathBuf,
    reserved: PathBuf,
    file: std::fs::File,
}

impl CredentialFile {
    fn reserve(path: &Path) -> Result<CredentialFile, Failure> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let unwritable = |err: std::io::Error| {
            let message = format!("couldn't create credential file {} ({err})", path.display());
            Failure::new(code::credential_file_unwritable, message)
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let reserved = path.with_file_name(format!(".{name}.latch-new"));
        let exists = |taken: &Path| {
            let message = format!(
                "{} already exists. Choose a different path for --credential-file",
                taken.display()
            );
            Err(Failure::new(code::credential_file_exists, message))
        };
        if path.symlink_metadata().is_ok() {
            return exists(&path);
        }
        if path.as_os_str().as_encoded_bytes().ends_with(b"/") {
            let message = format!(
                "{} names a folder: give --credential-file a file",
                path.display()
            );
            return Err(Failure::new(code::credential_file_unwritable, message));
        }
        // A missing folder is made private; one that exists is left as it is.
        if let Some(folder) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)
                .map_err(unwritable)?;
        }
        let opened = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            // A link there is "already exists", never followed.
            .custom_flags(libc::O_NOFOLLOW)
            .open(&reserved);
        let file = match opened {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                return exists(&reserved);
            }
            Err(err) => return Err(unwritable(err)),
        };
        // Looked for again now the reservation is this create's: a create
        // that held it before may have just published.
        if path.symlink_metadata().is_ok() {
            let _ = std::fs::remove_file(&reserved);
            return exists(&path);
        }
        Ok(CredentialFile {
            path,
            reserved,
            file,
        })
    }

    /// Plow made no agent: the reservation goes.
    fn abandon(self) {
        let _ = std::fs::remove_file(&self.reserved);
    }

    /// Writes the agent's Plow address, `token` and uid, links the file into
    /// place, and returns its path. Plow made `agent_uid`, so a credential
    /// that cannot be kept is said plainly.
    fn keep(
        mut self,
        api_base: &str,
        token: Option<&str>,
        agent_uid: &str,
    ) -> Result<PathBuf, Failure> {
        let written = match token {
            Some(token) => self
                .file
                .write_all(
                    format!(
                        "PLOW_API_BASE={api_base}\nPLOW_AGENT_TOKEN={token}\n# plow-agent-uid: {agent_uid}\n"
                    )
                    .as_bytes(),
                )
                .and_then(|()| self.file.sync_all())
                .and_then(|()| std::fs::hard_link(&self.reserved, &self.path))
                .map_err(|err| err.to_string()),
            None => Err("Plow sent no credential".to_string()),
        };
        let _ = std::fs::remove_file(&self.reserved);
        match written {
            Ok(()) => Ok(self.path),
            Err(why) => {
                let message = format!(
                    "agent {agent_uid} was created, but its credential couldn't be saved to {}: {why}. Without it the agent can't log in",
                    self.path.display()
                );
                let mut failure = Failure::new(code::credential_not_saved, message);
                failure.details = json!({"agent_uid": agent_uid, "path": self.path});
                Err(failure)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UID: &str = "0123456789abcdef0123456789abcdef";

    fn read(rules: Value) -> Result<HostRules, Failure> {
        HostRules::read("studio", rules)
    }

    #[test]
    fn standing_is_read_from_the_agent_map_and_deny_exec() {
        let rules = read(json!({"agents": {UID: "@ada:plow.co"},
            "deny_exec": {"every_agent": false, "agent_uids": [UID]}}))
        .unwrap();
        let standing = rules.standing(UID);
        assert_eq!(
            (standing.swarm_id.as_deref(), standing.exec_blocked),
            (Some("@ada:plow.co"), Some(true))
        );
        let other = rules.standing("fedcba9876543210fedcba9876543210");
        assert_eq!((other.swarm_id, other.exec_blocked), (None, Some(false)));
    }

    #[test]
    fn exec_blocked_is_unknown_only_when_the_host_says_so() {
        let rules = read(json!({"agents": {}, "deny_exec": null})).unwrap();
        assert_eq!(rules.standing(UID).exec_blocked, None);
    }

    #[test]
    fn a_missing_or_malformed_deny_exec_is_an_error_never_false() {
        for rules in [
            json!({"agents": {}}),
            json!({"agents": {}, "deny_exec": {}}),
            json!({"agents": {}, "deny_exec": {"every_agent": "yes", "agent_uids": []}}),
            json!({"agents": {}, "deny_exec": {"every_agent": false}}),
            json!({"agents": {}, "deny_exec": {"every_agent": false, "agent_uids": "all"}}),
            json!({"deny_exec": {"every_agent": false, "agent_uids": []}}),
        ] {
            let error = read(rules.clone()).unwrap_err();
            assert_eq!(error.code, "bad_host_answer", "{rules}");
            assert!(error.message.contains("studio"), "{error:?}");
        }
    }

    #[test]
    fn an_agent_plow_setup_made_is_found_by_the_uid_its_folder_notes() {
        let agents = tempfile::tempdir().unwrap();
        for (folder, uid) in [("elm", "u-other"), ("cypress", UID), ("by-hand", UID)] {
            let home = agents.path().join(folder).join(".plow");
            std::fs::create_dir_all(&home).unwrap();
            if folder != "by-hand" {
                std::fs::write(agents.path().join(folder).join(".kitchen.json"), "{}").unwrap();
            }
            let env = format!(
                "PLOW_API_BASE=https://api.plow.co\nPLOW_AGENT_TOKEN=t\n# plow-agent-uid: {uid}\n"
            );
            std::fs::write(home.join("agent.env"), env).unwrap();
        }
        std::fs::create_dir_all(agents.path().join("empty")).unwrap();
        assert_eq!(
            session_folder(agents.path(), UID),
            Some(agents.path().join("cypress"))
        );
        assert_eq!(session_folder(agents.path(), "u-none"), None);
        assert_eq!(session_folder(&agents.path().join("missing"), UID), None);
    }

    #[test]
    fn removing_names_the_session_to_stop_when_plow_setup_made_one() {
        let folder = Path::new("/Users/Sam Lee/Plow/agents/cypress");
        let found = removal_detail(true, Some(folder));
        assert!(
            found.ends_with(
                "A Claude Code session that plow setup started for it keeps running; to stop it, \
                 run: cd '/Users/Sam Lee/Plow/agents/cypress' && kitchen close"
            ),
            "{found}"
        );
        let unknown = removal_detail(true, None);
        assert!(unknown.ends_with("The program you run for it keeps running until you stop it."));
        assert_eq!(
            removal_detail(false, Some(folder)),
            "Its credential stops working at once, its line is freed and its chats are closed."
        );
    }
}
