//! `latch browser`: a real browser on a host, driven over a private pipe.
//!
//! - `engine.rs`: the pinned engine plugins (Chrome for Testing, Camoufox)
//!   and their checks.
//! - `setup.rs`: `latch browser setup`, which installs an engine later.
//! - `profile.rs`: each session's own browser profile in the state directory.
//! - `client.rs`: the agent's side; `latch browser …` commands.
//! - `host.rs`: the host's `browser` operation; sessions and their owners.
//! - `fill.rs`: the host's half of `fill`, for every vault kind.
//! - `plan.rs`: the canonical plan, and the short form that compiles to it.
//! - `suggest.rs`: what a fill may use on a page: offers, suggested
//!   mappings, and the checks every mapping passes.
//! - `steps.rs`: the host's step executor: `do`, `act`, confirmations,
//!   `find` and `wait`.
//! - `journal.rs`: each plan request's journal, for `do --history`.
//! - `opened.rs`: the sessions opened on the state folder, so one a host
//!   restart ended is told from one that never was.
//! - `model.rs`: the decision model, behind a swappable provider.
//! - `runtime.rs`: a session's browser worker, as the host starts and calls it.
//! - `session.rs`: one session's handle on its worker.
//! - `worker.rs`: the long-lived browser worker; runs each session's core.
//! - `core.rs`: the shared core: snapshots, refs, actions and results.
//! - `shown.rs`: what an answer shows the agent of a page.
//! - `reader.js`: the page reader the core runs in every frame.
//! - `driver.rs`: the driver contract every engine implements.
//! - `egress.rs`: where the browser may go, and the proxy it goes through.
//! - `cft.rs`: the Chrome for Testing driver.
//! - `cdp.rs`: the DevTools protocol over the engine's pipe.
//! - `terminal_browser.rs`: the owner's terminal-browser, an optional
//!   engine latch attaches to, through `cdp_bridge.rs`.
//! - `camoufox.rs`: the Camoufox driver, through the helper in `camoufox/`.
//! - `safari.rs`: the Safari driver, on the owner's own Safari.
//! - `tags.rs`: workaround tags for the audit of an agent's `eval`.

pub mod camoufox;
pub mod cdp;
mod cdp_bridge;
pub mod cft;
pub mod client;
pub mod core;
pub mod display;
pub mod driver;
pub mod egress;
pub mod engine;
mod fill;
pub mod handoff;
pub mod host;
pub(crate) mod journal;
mod judged;
pub mod model;
mod opened;
pub mod plan;
pub mod profile;
pub mod runtime;
#[cfg(target_os = "macos")]
pub mod safari;
pub mod session;
mod setup;
mod shown;
mod steps;
pub mod suggest;
pub mod tags;
pub mod terminal_browser;
// Real engines: on macOS always, on Linux only where one is installed.
#[cfg(all(test, any(target_os = "macos", feature = "linux-browser-tests")))]
mod tests;
pub mod worker;

/// The owner's own Safari, offered where an agent has no usable login:
/// with their permission, before asking them to sign in.
pub const OWN_SAFARI: &str = "On a Mac host the owner may already be signed in to this site in their own Safari. Unless they've already said yes in this chat, ask them first (\"May I use your Safari, where you're already signed in?\"); with their yes, open it with `latch browser --host H open --engine safari URL --intent CHAT/MESSAGE`, citing that message";
