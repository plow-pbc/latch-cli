//! Which Plow credential plow presents, and to which API base.
//!
//! The token, in order: `$PLOW_AGENT_TOKEN`; the file `$PLOW_TOKEN_FILE`,
//! either the bare token or an `agent.env`; `$PLOW_HOME/agent.env` (default
//! `~/.plow`); the cloud agent's `/config/secrets/plow-api-token`. With none
//! of them but a `PLOW_API_BASE`, plow is proxied: on an exe.dev VM the proxy
//! at that base puts the agent's token on every request, and plow sends a
//! placeholder. A token with spaces, line breaks or other characters a token
//! never has is refused as no credential, rather than sent and failing as an
//! unreachable Plow.
//!
//! The base, in order: `$PLOW_API_BASE`; `PLOW_API_BASE` in the `agent.env`
//! the token came from; `$PLOW_API_URL`; Plow's own API. A token and its base
//! stay paired: an `agent.env`'s base goes only with its own token, or alone
//! as the proxied form, so no other source's token is sent to it.
//!
//! Everything is read again on every resolve, so a rotated file just works.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::failure::{Failure, code};

/// Plow's API, when nothing names another.
const PLOW_API: &str = "https://api.plow.co";
const SECRETS_FILE: &str = "/config/secrets/plow-api-token";
/// What a proxied request carries for the proxy to replace.
const PROXIED_BEARER: &str = "proxied";

const NEXT: &str = "Put the agent's credential in $PLOW_HOME/agent.env (default ~/.plow/agent.env); each agent's session has its own PLOW_HOME. Or set PLOW_API_BASE to the VM's Plow proxy";

/// Where a credential can be found: the environment, read once, and the
/// files it names. No `Debug`: it holds the environment's token.
#[derive(Clone)]
pub struct Sources {
    agent_token: Option<String>,
    token_file: Option<PathBuf>,
    api_base: Option<String>,
    api_url: Option<String>,
    home: Option<PathBuf>,
    secrets_file: PathBuf,
}

impl Sources {
    pub fn from_env() -> Sources {
        Sources::from_vars(|name| std::env::var(name).ok())
    }

    /// From the variables `var` gives, as this process's environment would.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Sources {
        let var = |name: &str| var(name).map(|value| value.trim().to_string());
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        let home = (var("PLOW_HOME").map(PathBuf::from))
            .or_else(|| var("HOME").map(|home| Path::new(&home).join(".plow")));
        Sources {
            agent_token: var("PLOW_AGENT_TOKEN"),
            token_file: var("PLOW_TOKEN_FILE").map(PathBuf::from),
            api_base: var("PLOW_API_BASE").map(base),
            api_url: var("PLOW_API_URL").map(base),
            home,
            secrets_file: PathBuf::from(SECRETS_FILE),
        }
    }
}

/// Where the token came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Env,
    TokenFile,
    Home,
    Secrets,
    /// No token: the proxy at the base adds it.
    Proxied,
}

#[derive(Clone)]
pub struct Credential {
    pub source: Source,
    /// Without a trailing `/`; may carry a path, which every URL keeps.
    pub api_base: String,
    token: Option<String>,
}

impl Credential {
    /// What `Authorization: Bearer` carries.
    pub fn bearer(&self) -> &str {
        self.token.as_deref().unwrap_or(PROXIED_BEARER)
    }
}

/// Never the token.
impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (f.debug_struct("Credential"))
            .field("source", &self.source)
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

/// `$PLOW_HOME/agent.env`, as `latch agents new --own --credential-file`
/// writes it: literal `KEY=VALUE` lines, `#` lines are notes.
#[derive(Default)]
struct HomeFile {
    token: Option<String>,
    api_base: Option<String>,
}

pub fn resolve(sources: &Sources) -> Result<Credential, Failure> {
    // The file's base goes only with the file's own token, or alone.
    let (token, source, file_base) = if let Some(token) = &sources.agent_token {
        (
            Some(checked(token, &"$PLOW_AGENT_TOKEN")?),
            Source::Env,
            None,
        )
    } else if let Some(path) = &sources.token_file {
        let (token, file_base) = read_token_file(path)?;
        paired(sources, &file_base, path)?;
        (Some(token), Source::TokenFile, file_base)
    } else {
        let path = sources.home.as_ref().map(|home| home.join("agent.env"));
        let home = match &path {
            Some(path) => read_home(path)?,
            None => HomeFile::default(),
        };
        if let (Some(token), Some(path)) = (home.token, &path) {
            paired(sources, &home.api_base, path)?;
            (Some(token), Source::Home, home.api_base)
        } else if sources.secrets_file.exists() {
            let token = read_token(&sources.secrets_file)?;
            (Some(token), Source::Secrets, None)
        } else {
            (None, Source::Proxied, home.api_base)
        }
    };
    let proxy = sources.api_base.clone().or(file_base);
    if token.is_none() && proxy.is_none() {
        let message = "this machine has no Plow agent credential".to_string();
        return Err(Failure::new(code::no_credential, message).next(NEXT));
    }
    let api_base = (proxy.or(sources.api_url.clone())).unwrap_or_else(|| PLOW_API.to_string());
    Ok(Credential {
        source,
        api_base,
        token,
    })
}

/// A base as every URL is built on it: without a trailing `/`.
fn base(mut base: String) -> String {
    base.truncate(base.trim_end_matches('/').len());
    base
}

/// Refuses a file's base other than the environment's: its token is for it.
/// Names neither base, as either may carry a secret.
fn paired(sources: &Sources, file_base: &Option<String>, path: &Path) -> Result<(), Failure> {
    if let (Some(env), Some(file)) = (&sources.api_base, file_base)
        && env != file
    {
        let path = path.display();
        let message = format!(
            "{path}'s credential is for its own PLOW_API_BASE, not the one in the environment"
        );
        let next = "Unset PLOW_API_BASE in the environment to use the file's";
        return Err(Failure::new(code::not_configured, message).next(next));
    }
    Ok(())
}

/// A file holding only the token. Errors name the file, never its contents.
fn read_token(path: &Path) -> Result<String, Failure> {
    let text = std::fs::read_to_string(path).map_err(|err| unreadable(path, err))?;
    checked(text.trim(), &path.display())
}

/// `$PLOW_TOKEN_FILE`: an `agent.env`, giving its token and base, or else
/// the bare token.
fn read_token_file(path: &Path) -> Result<(String, Option<String>), Failure> {
    let text = std::fs::read_to_string(path).map_err(|err| unreadable(path, err))?;
    let from = path.display();
    let ours = |found: Option<(&str, &str)>| {
        matches!(found, Some(("PLOW_AGENT_TOKEN" | "PLOW_API_BASE", _)))
    };
    if !assignments(&text).any(ours) {
        return Ok((checked(text.trim(), &from)?, None));
    }
    // An agent.env says all it means: a line dropped here would send the
    // token somewhere else, or cut short.
    let file = parse_home(&text, path)?;
    let wrong = if assignments(&text).any(|found| found.is_none()) {
        "a line that is not KEY=VALUE"
    } else if file.api_base.is_none() {
        "no value for PLOW_API_BASE"
    } else if !file.api_base.as_deref().is_some_and(http_with_host) {
        "a PLOW_API_BASE that is not an http or https address with a host"
    } else {
        let token = checked(file.token.as_deref().unwrap_or(""), &from)?;
        return Ok((token, file.api_base));
    };
    let message = format!("the Plow credential {from} has {wrong}");
    let next = format!(
        "Write {from} as `latch agents new --own --credential-file` does: PLOW_API_BASE and PLOW_AGENT_TOKEN, one KEY=VALUE per line"
    );
    Err(Failure::new(code::not_configured, message).next(&next))
}

fn read_home(path: &Path) -> Result<HomeFile, Failure> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_home(&text, path),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(HomeFile::default()),
        Err(err) => Err(unreadable(path, err)),
    }
}

fn parse_home(text: &str, path: &Path) -> Result<HomeFile, Failure> {
    let mut home = HomeFile::default();
    for (key, value) in assignments(text).flatten() {
        match key {
            "PLOW_AGENT_TOKEN" => home.token = Some(checked(value, &path.display())?),
            "PLOW_API_BASE" if !value.is_empty() => home.api_base = Some(base(value.to_string())),
            _ => {}
        }
    }
    Ok(home)
}

/// A base its token can go to: a URL every path is appended to keeps its host.
fn http_with_host(base: &str) -> bool {
    reqwest::Url::parse(base)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

/// An `agent.env`'s lines that are neither blank nor `#` notes: each its
/// KEY and VALUE, or `None` where it is not `KEY=VALUE`.
fn assignments(text: &str) -> impl Iterator<Item = Option<(&str, &str)>> {
    (text.lines().map(str::trim))
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split_once('=').map(|(k, v)| (k.trim(), v.trim())))
}

fn unreadable(path: &Path, err: std::io::Error) -> Failure {
    let message = format!("cannot read the Plow credential {}: {err}", path.display());
    Failure::new(code::no_credential, message).next(NEXT)
}

/// A token as a bearer header can carry it: one run of visible ASCII.
/// Errors name where it came from, never the token.
fn checked(token: &str, from: &dyn fmt::Display) -> Result<String, Failure> {
    let message = if token.is_empty() {
        format!("the Plow credential {from} is empty")
    } else if !token.bytes().all(|b| b.is_ascii_graphic()) {
        format!(
            "the Plow credential {from} is not a token: it holds spaces, line breaks or other characters a token never has"
        )
    } else {
        return Ok(token.to_string());
    };
    let next = format!("Put the agent's token in {from}");
    Err(Failure::new(code::no_credential, message).next(&next))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine with `vars` set and its files in a folder of its own: the
    /// home is `<dir>/.plow`, the cloud token file `<dir>/secret`.
    struct Machine {
        dir: tempfile::TempDir,
        vars: Vec<(&'static str, String)>,
    }

    impl Machine {
        fn new() -> Machine {
            Machine {
                dir: tempfile::tempdir().unwrap(),
                vars: Vec::new(),
            }
        }

        fn var(mut self, name: &'static str, value: &str) -> Machine {
            self.vars.push((name, value.to_string()));
            self
        }

        fn file(self, name: &str, text: &str) -> Machine {
            let path = self.dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            self
        }

        fn path(&self, name: &str) -> String {
            self.dir.path().join(name).display().to_string()
        }

        fn resolve(&self) -> Result<Credential, Failure> {
            let mut sources = Sources::from_vars(|name| {
                if name == "HOME" {
                    return Some(self.dir.path().display().to_string());
                }
                let found = self.vars.iter().find(|(var, _)| *var == name);
                found.map(|(_, value)| value.clone())
            });
            sources.secrets_file = self.dir.path().join("secret");
            resolve(&sources)
        }

        fn found(&self) -> (Source, String, String) {
            let credential = self.resolve().unwrap();
            let bearer = credential.bearer().to_string();
            (credential.source, credential.api_base, bearer)
        }

        fn refused(&self) -> &'static str {
            self.resolve().unwrap_err().code.name
        }
    }

    const HOME_FILE: &str = "# plow-agent-uid: agt_1\nPLOW_API_BASE=https://home.example/\nPLOW_AGENT_TOKEN=home-token\n";

    #[test]
    fn the_token_comes_from_the_first_source_that_has_one() {
        let all = Machine::new()
            .file(".plow/agent.env", HOME_FILE)
            .file("secret", "secret-token\n")
            .file("raw", " raw-token\n");
        let raw = all.path("raw");
        let all = all
            .var("PLOW_TOKEN_FILE", &raw)
            .var("PLOW_AGENT_TOKEN", "env-token");
        assert_eq!(all.found().0, Source::Env);
        assert_eq!(all.found().2, "env-token");

        let all = Machine {
            vars: all.vars[..1].to_vec(),
            ..all
        };
        assert_eq!(all.found().0, Source::TokenFile);
        assert_eq!(all.found().2, "raw-token");

        let all = Machine {
            vars: vec![],
            ..all
        };
        let home = all.found();
        assert_eq!(
            home,
            (
                Source::Home,
                "https://home.example".into(),
                "home-token".into()
            )
        );

        let secrets = Machine::new().file("secret", "secret-token");
        let found = secrets.found();
        assert_eq!(
            found,
            (Source::Secrets, PLOW_API.into(), "secret-token".into())
        );
    }

    #[test]
    fn a_base_without_a_token_is_proxied_and_sends_the_placeholder() {
        let env = Machine::new().var("PLOW_API_BASE", "https://plow-x.int.exe.xyz/");
        let found = env.found();
        assert_eq!(
            found,
            (
                Source::Proxied,
                "https://plow-x.int.exe.xyz".into(),
                "proxied".into()
            )
        );

        let home = Machine::new().file(".plow/agent.env", "PLOW_API_BASE=https://p.example/plow\n");
        assert_eq!(home.found().1, "https://p.example/plow");
        assert_eq!(home.found().0, Source::Proxied);
    }

    #[test]
    fn the_base_comes_from_the_environment_then_the_home_file_then_plow_api_url() {
        let home = Machine::new().file(".plow/agent.env", "PLOW_AGENT_TOKEN=t\n");
        let home = home.var("PLOW_API_URL", "https://direct.example");
        assert_eq!(home.found().1, "https://direct.example");

        let home = home.file(".plow/agent.env", HOME_FILE);
        assert_eq!(home.found().1, "https://home.example");

        let both = home.var("PLOW_API_BASE", "https://home.example");
        assert_eq!(both.found().1, "https://home.example");

        let token = Machine::new().var("PLOW_AGENT_TOKEN", "t");
        let token = token.var("PLOW_API_BASE", "https://base.example");
        let token = token.var("PLOW_API_URL", "https://direct.example");
        assert_eq!(token.found().1, "https://base.example");
    }

    #[test]
    fn the_home_files_base_goes_only_with_its_own_token() {
        let home = ".plow/agent.env";
        let env = Machine::new()
            .file(home, HOME_FILE)
            .var("PLOW_AGENT_TOKEN", "t");
        assert_eq!(env.found(), (Source::Env, PLOW_API.into(), "t".into()));

        let file = Machine::new().file(home, HOME_FILE).file("raw", "t");
        let raw = file.path("raw");
        let file = file
            .var("PLOW_TOKEN_FILE", &raw)
            .var("PLOW_API_URL", "https://direct.example");
        assert_eq!(file.found().1, "https://direct.example");

        let secrets = Machine::new().file(home, "PLOW_API_BASE=https://home.example\n");
        let secrets = secrets.file("secret", "secret-token");
        assert_eq!(
            secrets.found(),
            (Source::Secrets, PLOW_API.into(), "secret-token".into())
        );
    }

    #[test]
    fn plow_home_moves_the_home_file() {
        let machine = Machine::new().file("other/agent.env", HOME_FILE);
        let other = machine.path("other");
        assert_eq!(machine.var("PLOW_HOME", &other).found().0, Source::Home);
    }

    #[test]
    fn each_broken_setup_has_its_code() {
        assert_eq!(Machine::new().refused(), "no_credential");
        // PLOW_API_URL names where to go, not a proxy: still no credential.
        let direct = Machine::new().var("PLOW_API_URL", "https://direct.example");
        assert_eq!(direct.refused(), "no_credential");

        let missing = Machine::new().var("PLOW_TOKEN_FILE", "/nonexistent/plow-token");
        assert_eq!(missing.refused(), "no_credential");
        let empty = Machine::new().file("raw", "\n");
        let raw = empty.path("raw");
        assert_eq!(
            empty.var("PLOW_TOKEN_FILE", &raw).refused(),
            "no_credential"
        );
        let empty_home = Machine::new().file(".plow/agent.env", "PLOW_AGENT_TOKEN=\n");
        assert_eq!(empty_home.refused(), "no_credential");
        let empty_secret = Machine::new().file("secret", "");
        assert_eq!(empty_secret.refused(), "no_credential");
        // A named agent.env with no base, a base that is no http(s)
        // address with a host, or a token wrapped onto a second line.
        for text in [
            "PLOW_API_BASE=\nPLOW_AGENT_TOKEN=t\n",
            "PLOW_AGENT_TOKEN=t\nPLOW_API_URL=https://p.example\n",
            "PLOW_API_BASE=http:\nPLOW_AGENT_TOKEN=t\n",
            "PLOW_API_BASE=p.example\nPLOW_AGENT_TOKEN=t\n",
            "PLOW_API_BASE=https://p.example\nPLOW_AGENT_TOKEN=ab\ncd\n",
        ] {
            let named = Machine::new().file("agent.env", text);
            let path = named.path("agent.env");
            assert_eq!(
                named.var("PLOW_TOKEN_FILE", &path).refused(),
                "not_configured"
            );
        }
        let spaced = Machine::new().var("PLOW_AGENT_TOKEN", "a b");
        assert_eq!(spaced.refused(), "no_credential");

        // The home file, and the same file named by PLOW_TOKEN_FILE.
        for (path, named) in [(".plow/agent.env", false), ("agent.env", true)] {
            let conflict = Machine::new().file(path, HOME_FILE);
            let conflict = match named {
                true => {
                    let path = conflict.path(path);
                    conflict.var("PLOW_TOKEN_FILE", &path)
                }
                false => conflict,
            };
            let conflict = conflict.var("PLOW_API_BASE", "https://elsewhere.example");
            assert_eq!(conflict.refused(), "not_configured");
        }
    }

    #[test]
    fn neither_the_debug_form_nor_an_error_shows_the_token() {
        let machine = Machine::new().file("raw", "s3cret-token-value");
        let raw = machine.path("raw");
        let credential = machine.var("PLOW_TOKEN_FILE", &raw).resolve().unwrap();
        assert!(!format!("{credential:?}").contains("s3cret"));
    }
}
