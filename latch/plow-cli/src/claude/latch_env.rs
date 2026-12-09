//! What a Claude Code session's `latch` needs to run as this machine's Plow
//! agent. The plugin's module asks for it through the internal `latch_env`
//! tool when the session starts and sets it in the session's environment,
//! which every Bash command then inherits.

use std::ffi::OsStr;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::auth;

/// The variables to set, by name: `LATCH_STATE_DIR`, a state folder of the
/// agent's own in plow's (`plow_home`), so latch never uses the owner's
/// `~/.latch`; plow's credential, which on a Mac is the agent's token and its
/// API base, and behind an exe.dev proxy only the base, which the proxy adds
/// the token to; and `PATH` with `home`'s `.local/bin`, where latch installs,
/// when `path` lacks it. Without a credential latch gets its folder alone, and
/// plow's tools say what is missing.
pub(super) fn latch_env(
    sources: &auth::Sources,
    plow_home: &Path,
    home: &Path,
    path: Option<&OsStr>,
) -> Value {
    let mut env = Map::new();
    let latch = plow_home.join("latch");
    env.insert("LATCH_STATE_DIR".into(), json!(latch.to_string_lossy()));
    if let Ok(credential) = auth::resolve(sources) {
        env.insert("PLOW_API_BASE".into(), json!(credential.api_base));
        if let Some(token) = credential.token() {
            env.insert("PLOW_AGENT_TOKEN".into(), json!(token));
        }
    }
    let bin = home.join(".local/bin");
    let mut dirs: Vec<_> = std::env::split_paths(path.unwrap_or_default()).collect();
    if !dirs.contains(&bin) {
        dirs.push(bin);
        let path = std::env::join_paths(dirs).expect("PATH holds no `:`");
        env.insert("PATH".into(), json!(path.to_string_lossy()));
    }
    Value::Object(env)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;

    use super::*;

    /// Sources with only `vars` and no secrets mount, whatever this machine has.
    fn sources(home: &Path, vars: &[(&str, &str)]) -> auth::Sources {
        let vars: HashMap<String, String> = (vars.iter())
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        auth::Sources::from_vars(|name| vars.get(name).cloned())
            .with_secrets_file(home.join("no-secrets"))
    }

    #[test]
    fn on_a_mac_latch_is_the_agent_with_its_token() {
        let home = tempfile::tempdir().unwrap();
        let plow_home = home.path().join(".plow");
        fs::create_dir_all(&plow_home).unwrap();
        let agent_env = "PLOW_API_BASE=http://plow.test/\nPLOW_AGENT_TOKEN=tok_agent\n";
        fs::write(plow_home.join("agent.env"), agent_env).unwrap();
        let sources = sources(home.path(), &[("HOME", home.path().to_str().unwrap())]);

        let env = latch_env(
            &sources,
            &plow_home,
            home.path(),
            Some("/usr/bin:/bin".as_ref()),
        );

        let local_bin = home.path().join(".local/bin");
        assert_eq!(
            env,
            json!({
                "LATCH_STATE_DIR": plow_home.join("latch"),
                "PLOW_API_BASE": "http://plow.test",
                "PLOW_AGENT_TOKEN": "tok_agent",
                "PATH": format!("/usr/bin:/bin:{}", local_bin.display()),
            })
        );
    }

    #[test]
    fn behind_a_proxy_latch_has_the_base_and_no_token() {
        let home = tempfile::tempdir().unwrap();
        let plow_home = home.path().join(".plow");
        let sources = sources(
            home.path(),
            &[
                ("HOME", home.path().to_str().unwrap()),
                ("PLOW_API_BASE", "https://plow-vm.int.exe.xyz"),
            ],
        );
        let local_bin = home.path().join(".local/bin");
        let path = format!("{}:/usr/bin", local_bin.display());

        let env = latch_env(&sources, &plow_home, home.path(), Some(path.as_ref()));

        // Already on PATH, so PATH is left as it is.
        assert_eq!(
            env,
            json!({
                "LATCH_STATE_DIR": plow_home.join("latch"),
                "PLOW_API_BASE": "https://plow-vm.int.exe.xyz",
            })
        );
    }

    #[test]
    fn without_a_credential_latch_still_gets_its_own_folder() {
        let home = tempfile::tempdir().unwrap();
        let plow_home = home.path().join(".plow");
        let sources = sources(home.path(), &[("HOME", home.path().to_str().unwrap())]);

        let env = latch_env(&sources, &plow_home, home.path(), None);

        assert_eq!(env["LATCH_STATE_DIR"], json!(plow_home.join("latch")));
        assert!(env.get("PLOW_API_BASE").is_none(), "{env}");
        assert!(env.get("PLOW_AGENT_TOKEN").is_none(), "{env}");
    }
}
