//! Hiding credential-looking values from what people are shown: the serve
//! dashboard, `serve.log`, `latch audit` and anything else that displays a
//! command. It is
//! best effort and can miss things, and says so (`NOTE`). The audit log
//! keeps each command encrypted. Earlier Plow history is masked before judgment.

use serde_json::{Value, json};

/// What a display says next to commands shown through this module.
pub const NOTE: &str =
    "credential-looking values in commands are hidden, best effort: some can slip through";

/// An operation's audit details as shown to people: an exec's argv, and
/// everything of a browser action the gatekeeper judged, with
/// credential-looking values hidden; the rest as it is.
pub fn shown(op: &str, args: &Value) -> Value {
    let mut shown = args.clone();
    if op == "exec"
        && let Ok(words) = serde_json::from_value::<Vec<String>>(args["argv"].clone())
    {
        shown["argv"] = json!(argv(&words));
    }
    if op == "browser" {
        for path in [
            "/judged",
            "/fallback/judged",
            "/judgments",
            "/fallback/judgments",
        ] {
            if let Some(judged) = shown.pointer_mut(path) {
                hide_in(judged);
            }
        }
    }
    shown
}

/// Hides the credential-looking words of every string in `value`.
pub fn hide_in(value: &mut Value) {
    match value {
        Value::String(words) => {
            let split: Vec<String> = words.split_whitespace().map(str::to_string).collect();
            *words = argv(&split).join(" ");
        }
        Value::Array(values) => values.iter_mut().for_each(hide_in),
        Value::Object(values) => values.values_mut().for_each(hide_in),
        _ => {}
    }
}

const FLAGS: &[&str] = &[
    "--password",
    "--passwd",
    "--token",
    "--secret",
    "--api-key",
    "--apikey",
    "--access-key",
    "--client-secret",
];

/// Withhold credentials and grouped sign-in codes. Mask other
/// digit-bearing words before sending chat history for judgment.
pub(crate) fn history_text(text: &str) -> Option<String> {
    masked_history(text).and_then(|(text, grouped)| (!grouped).then_some(text))
}

/// The masked text and whether grouped digits require withholding it outside proposals.
pub(crate) fn masked_history(text: &str) -> Option<(String, bool)> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("sign-in code")
        || lower.contains("sign in code")
        || lower.contains("verification code")
        || lower.contains("one-time code")
        || mask(&[text.into()], false)[0] != text
    {
        return None;
    }
    // Exclude currency amounts when counting digits in a grouped code.
    let currency = ['$', '€', '£', '¥'];
    // Mark byte ranges on the original text so grouping cannot split a
    // digit-bearing word and expose the rest of it to the judge.
    let mut sensitive = Vec::with_capacity(text.len());
    let mut grouped = false;
    let mut end = 0;
    let mut money = false;
    for mut part in text.split_inclusive(|c: char| c.is_alphabetic() || currency.contains(&c)) {
        end += part.len();
        if money {
            part = part.trim_start_matches(|c: char| c.is_numeric() || matches!(c, ',' | '.'));
        }
        money = part.ends_with(currency);
        let digits = part.matches(char::is_numeric).count();
        grouped |= digits >= 4;
        sensitive.resize(end - part.len(), false);
        sensitive.resize(end, digits >= 3);
    }
    let labels = "code verif otp cvv cvc passphrase credential 2fa mfa passkey authenticator wifi wi-fi wi‑fi networkkey";
    let access = "pin pwd pw key door gate lock keypad alarm combination".split_whitespace();
    let mut words = lower.split(|c: char| !c.is_alphabetic());
    if grouped
        && (FLAGS.iter().any(|flag| lower.contains(&flag[2..]))
            || labels.split_whitespace().any(|word| lower.contains(word))
            || words.any(|w| access.clone().any(|k| w.trim_end_matches('s') == k)))
    {
        return None;
    }
    let mut start = 0;
    let mut out = String::new();
    let boundary = |c: char| !c.is_alphanumeric() && c != '-';
    for part in text.split_inclusive(boundary) {
        let word = part.trim_end_matches(boundary);
        let len = word.chars().count();
        let amount = out.ends_with(currency) && word.chars().all(|c| c.is_ascii_digit());
        if !amount && len >= 4 && word.contains(char::is_numeric) {
            out.push_str(&"#".repeat(len));
            out.push_str(&part[word.len()..]);
        } else {
            out.extend(part.char_indices().map(|(i, c)| {
                let hide = grouped && sensitive[start + i] && c.is_numeric();
                if hide { '#' } else { c }
            }));
        }
        start += part.len();
    }
    Some((out, grouped))
}

/// Credential-looking argv for display only; never use this to run or judge a command.
pub fn argv(argv: &[String]) -> Vec<String> {
    mask(argv, true)
}

fn mask(argv: &[String], command: bool) -> Vec<String> {
    const MARK: &str = "[redacted]";
    const HEADERS: &[&str] = &["authorization:", "proxy-authorization:"];
    const SCHEMES: &[&str] = &["bearer", "basic", "token"];
    let schemes = if command { SCHEMES } else { &["bearer"] };
    const QUERY: &[&str] = &[
        "token",
        "key",
        "secret",
        "password",
        "sig",
        "signature",
        "access_token",
    ];
    let boundary = |c: char| c.is_ascii_whitespace() || "\"'`;|()<>".contains(c);
    let url_end = |c: char| c.is_ascii_whitespace() || "\"'`".contains(c);
    // A split header may put its scheme before the credential argument.
    let mut next = None;
    argv.iter()
        .map(|arg| {
            let lower = arg.to_ascii_lowercase();
            if let Some(header) = next.take() {
                if header && SCHEMES.contains(&lower.trim()) {
                    next = Some(false);
                }
                return MARK.to_string();
            }
            let mut spans = Vec::new();
            for prefix in FLAGS.iter().chain(HEADERS).chain(schemes) {
                for (start, _) in lower.match_indices(*prefix) {
                    if start > 0 && !boundary(arg[..start].chars().next_back().unwrap()) {
                        continue;
                    }
                    let mut from = start + prefix.len();
                    let inline = FLAGS.contains(prefix) && lower[from..].starts_with('=');
                    if inline {
                        from += 1;
                    } else if !HEADERS.contains(prefix)
                        && from < arg.len()
                        && !arg.as_bytes()[from].is_ascii_whitespace()
                    {
                        continue;
                    }
                    from += arg[from..].len()
                        - arg[from..].trim_start_matches(char::is_whitespace).len();
                    if from == arg.len() && !inline {
                        next = Some(HEADERS.contains(prefix));
                    } else if HEADERS.contains(prefix) && SCHEMES.contains(&lower[from..].trim()) {
                        next = Some(false);
                    }
                    // Conservatively hide the rest of this argument, including quoted spaces
                    // in a shell script. Other argv entries stay readable.
                    if from < arg.len() {
                        spans.push((from, arg.len()));
                    }
                }
            }
            for (equals, _) in lower.match_indices('=') {
                let name = lower[..equals].rsplit(boundary).next().unwrap();
                if name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && ["_token", "_key", "_secret", "password"]
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
                {
                    spans.push((equals + 1, arg.len()));
                }
            }
            for (scheme, _) in lower.match_indices("://") {
                let start = scheme + 3;
                let end = arg[start..]
                    .find(|c: char| "/?#".contains(c) || url_end(c))
                    .map_or(arg.len(), |i| start + i);
                if let Some(at) = arg[start..end].rfind('@')
                    && arg[start..start + at].contains(':')
                {
                    spans.push((start, start + at));
                }
            }
            for (start, _) in lower.match_indices(['?', '&']) {
                let tail = &lower[start + 1..];
                let Some(equals) = tail.find('=') else {
                    continue;
                };
                if QUERY.contains(&&tail[..equals]) {
                    let from = start + 1 + equals + 1;
                    let end = arg[from..]
                        .find(|c: char| "&#".contains(c) || url_end(c))
                        .map_or(arg.len(), |i| from + i);
                    spans.push((from, end));
                }
            }
            // A long run of token characters looks like a credential, unless
            // it is part of a path that exists on this host.
            let mut run = 0;
            for (i, c) in arg.char_indices().chain(std::iter::once((arg.len(), ' '))) {
                if c.is_ascii_alphanumeric() || "+/=_-".contains(c) {
                    run += 1;
                } else {
                    if run >= 32
                        && !(command && existing_path(arg, i - run, i))
                        && !spans.iter().any(|&(start, end)| start < i && end > i - run)
                    {
                        spans.push((i - run, i));
                    }
                    run = 0;
                }
            }
            spans.sort_unstable();
            let mut shown = String::new();
            let mut cursor = 0;
            for (start, end) in spans {
                if start >= cursor {
                    shown.push_str(&arg[cursor..start]);
                    shown.push_str(MARK);
                }
                cursor = cursor.max(end);
            }
            shown.push_str(&arg[cursor..]);
            shown
        })
        .collect()
}

/// Whether the word in `arg` that the run `start..end` is part of is, up
/// to the end of the name the run stops in (a file's `.txt` included), a
/// path that exists on this host: one from `/`, or from the home folder
/// after `~`.
fn existing_path(arg: &str, start: usize, end: usize) -> bool {
    let boundary = |c: char| c.is_ascii_whitespace() || "\"'`;|()<>=".contains(c);
    let word = arg[..start].rfind(boundary).map_or(0, |at| at + 1);
    let end = if arg[..end].ends_with('/') {
        end
    } else {
        arg[end..]
            .find(|c: char| c == '/' || boundary(c))
            .map_or(arg.len(), |at| end + at)
    };
    // A flag's value: `--workdir=/path`.
    let path = &arg[word..end];
    let path = path.split_once('=').map_or(path, |(_, value)| value);
    let path = if let Some(rest) = path.strip_prefix("~/") {
        match std::env::var_os("HOME") {
            Some(home) => std::path::Path::new(&home).join(rest),
            None => return false,
        }
    } else if path.starts_with('/') {
        std::path::PathBuf::from(path)
    } else {
        return false;
    };
    path.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(words: &[&str]) -> Vec<String> {
        argv(&words.iter().map(|word| (*word).into()).collect::<Vec<_>>())
    }

    #[test]
    fn history_withholds_sign_in_codes() {
        assert_eq!(history_text("Fee $1200").as_deref(), Some("Fee $1200"));
        for code in ["123–456", "Sign-in code A3", "Code 482913", "PASSWORD= 1"] {
            assert_eq!(history_text(code), None);
        }
        for token in ["X7K-9QP", "abc123def456", "a1bcdefghijklmnopqrstuvw"] {
            let masked = "#".repeat(token.len());
            assert_eq!(history_text(token).as_ref(), Some(&masked));
            let query = format!("?code={token}");
            assert_eq!(history_text(&query), Some(format!("?code={masked}")));
        }
    }

    #[test]
    fn credential_headers_and_schemes_are_redacted() {
        for header in ["Authorization:", "Proxy-Authorization:"] {
            for scheme in ["Bearer", "Basic", "token"] {
                assert_eq!(
                    shown(&[
                        "curl",
                        "-H",
                        &format!("{header} {scheme} header-credential"),
                        "https://example.com"
                    ]),
                    [
                        "curl",
                        "-H",
                        &format!("{header} [redacted]"),
                        "https://example.com"
                    ]
                );
                assert_eq!(
                    shown(&[header, scheme, "header-credential"]),
                    [header, "[redacted]", "[redacted]"]
                );
                assert_eq!(
                    shown(&[scheme, "scheme-credential"]),
                    [scheme, "[redacted]"]
                );
            }
        }
        assert_eq!(
            shown(&["authorization:custom-credential"]),
            ["authorization:[redacted]"]
        );
        assert_eq!(
            shown(&["curl -H 'Authorization: Bearer short-secret' && echo done"]),
            ["curl -H 'Authorization: [redacted]"]
        );
    }

    #[test]
    fn credential_flags_are_redacted_in_both_forms() {
        for flag in [
            "--password",
            "--passwd",
            "--token",
            "--secret",
            "--api-key",
            "--apikey",
            "--access-key",
            "--client-secret",
        ] {
            assert_eq!(
                shown(&["tool", flag, "two word secret", "--verbose"]),
                ["tool", flag, "[redacted]", "--verbose"]
            );
            assert_eq!(
                shown(&["tool", &format!("{flag}=two word secret")]),
                ["tool", &format!("{flag}=[redacted]")]
            );
            assert_eq!(
                shown(&[&format!("tool {flag} 'two word secret' --verbose")]),
                [format!("tool {flag} [redacted]")]
            );
        }
        assert_eq!(
            shown(&["tool", "--password", "Basic", "public"]),
            ["tool", "--password", "[redacted]", "public"]
        );
        assert_eq!(
            shown(&["tool", "--password=Bearer", "public"]),
            ["tool", "--password=[redacted]", "public"]
        );
        assert_eq!(
            shown(&["tool", "--token=", "public"]),
            ["tool", "--token=", "public"]
        );
        assert_eq!(
            shown(&["tool", "--tokenizer=ordinary", "-p8080"]),
            ["tool", "--tokenizer=ordinary", "-p8080"]
        );
    }

    #[test]
    fn url_credentials_and_sensitive_query_values_are_redacted() {
        assert_eq!(
            shown(&["https://user:pass@example.com/path?view=full"]),
            ["https://[redacted]@example.com/path?view=full"]
        );
        assert_eq!(
            shown(&["https://user:p(a);s@example.com/?token=a;b(c)|d&ok=yes"]),
            ["https://[redacted]@example.com/?token=[redacted]&ok=yes"]
        );
        for key in [
            "token",
            "key",
            "secret",
            "password",
            "sig",
            "signature",
            "access_token",
        ] {
            assert_eq!(
                shown(&[&format!(
                    "https://example.com/?view=full&{key}=short%20secret&count=2#part"
                )]),
                [format!(
                    "https://example.com/?view=full&{key}=[redacted]&count=2#part"
                )]
            );
            assert_eq!(
                shown(&[&format!("https://example.com/?{key}=short-secret")]),
                [format!("https://example.com/?{key}=[redacted]")]
            );
        }
    }

    #[test]
    fn credential_environment_assignments_are_redacted() {
        for name in [
            "FOO_TOKEN",
            "API_KEY",
            "APP_SECRET",
            "PASSWORD",
            "DB_PASSWORD",
            "DBPASSWORD",
        ] {
            assert_eq!(
                shown(&["env", &format!("{name}=two word secret"), "tool"]),
                ["env", &format!("{name}=[redacted]"), "tool"]
            );
        }
        assert_eq!(shown(&["env MODE=test tool"]), ["env MODE=test tool"]);
    }

    #[test]
    fn long_credential_looking_runs_are_redacted() {
        let token = "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY";
        assert_eq!(
            shown(&["tool", token, &format!("prefix:{token}:suffix")]),
            ["tool", "[redacted]", "prefix:[redacted]:suffix"]
        );
        assert_eq!(
            shown(&["ordinary", "short-token", "the owner", "日本語"]),
            ["ordinary", "short-token", "the owner", "日本語"]
        );
        // A path that exists on this host stays readable; one that doesn't,
        // and a key with slashes, are hidden.
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("plow-pbc/latch-cli/latch-cli/dev-g134");
        std::fs::create_dir_all(&deep).unwrap();
        let path = format!("ls '{}/.latch'", deep.display());
        assert_eq!(shown(&[&path]), [path.as_str()]);
        let workdir = format!("--workdir={}", deep.display());
        assert_eq!(shown(&[&workdir]), [workdir.as_str()]);
        // A file whose name has a dot in it is a path that exists too.
        let file = deep.join("notes.txt");
        std::fs::write(&file, "").unwrap();
        let file = file.display().to_string();
        assert_eq!(shown(&["cat", &file]), ["cat", file.as_str()]);
        let script = format!("date > {file}");
        assert_eq!(
            shown(&["/bin/sh", "-c", &script]),
            ["/bin/sh", "-c", &script]
        );
        // Past where the path exists, a long run is hidden again.
        let missing = format!("{}/Ab3dE5fG/H7jK9mN1/P3qR5sT7/U9vWx", deep.display());
        assert!(shown(&[&missing])[0].ends_with("[redacted]"));
        assert_eq!(
            shown(&["set", "Ab3dE5fG/H7jK9mN1/P3qR5sT7/U9vWx"]),
            ["set", "[redacted]"]
        );
        assert_eq!(
            shown(&["cat", "/Ab3dE5fG/H7jK9mN1/P3qR5sT7/U9vWx"]),
            ["cat", "[redacted]"]
        );
    }
}

#[cfg(test)]
mod shown_tests {
    use super::*;

    #[test]
    fn an_exec_is_shown_with_its_credentials_hidden_and_other_ops_as_they_are() {
        let exec =
            json!({"argv": ["curl", "-H", "Authorization: Bearer abc123def456"], "workdir": "/w"});
        let display = shown("exec", &exec);
        assert_eq!(
            display["argv"],
            json!(["curl", "-H", "Authorization: [redacted]"])
        );
        assert_eq!(display["workdir"], "/w");
        let file = json!({"path": "/w/token.txt"});
        assert_eq!(shown("file_get", &file), file);
    }

    #[test]
    fn a_judged_browser_plans_steps_are_shown_with_their_credentials_hidden() {
        let audit = json!({"command": "do", "judged": {"kind": "browser_plan", "steps": [
            {"step": "type e4 --password hunter2-made-up"},
            {"step": "type e5 v1", "values": {"v1": "Authorization: Bearer abc123def456"}},
            {"step": "click e9"}]}});
        let display = shown("browser", &audit);
        let steps = &display["judged"]["steps"];
        assert_eq!(steps[0]["step"], "type e4 --password [redacted]");
        let header = steps[1]["values"]["v1"].as_str().unwrap();
        assert!(
            header.starts_with("Authorization:") && !header.contains("abc123def456"),
            "{header}"
        );
        assert_eq!(steps[2]["step"], "click e9");
        assert_eq!(display["command"], "do");
        let url = "https://u:site-credential-88@shop.example/";
        let retry =
            json!({"fallback":{"judged":{"url":url}}, "judgments":[{"judged":{"url":url}}]});
        let display = shown("browser", &retry).to_string();
        assert!(!display.contains("site-credential-88"), "{display}");
        // Anything else the judge saw is hidden the same way.
        let audit = json!({"command": "do", "judged": {"kind": "browser_plan",
            "facts": {"header": "Authorization: Bearer fact-credential-77"},
            "sites": ["https://u:site-credential-88@shop.example/"]}});
        let display = shown("browser", &audit).to_string();
        assert!(!display.contains("fact-credential-77"), "{display}");
        assert!(!display.contains("site-credential-88"), "{display}");
    }

    #[test]
    fn an_exec_whose_argv_is_not_a_list_of_words_is_shown_as_it_is() {
        for args in [
            json!({"argv": 1}),
            json!({"argv": {"kept": ["a"]}}),
            json!(7),
        ] {
            assert_eq!(shown("exec", &args), args);
        }
    }
}
