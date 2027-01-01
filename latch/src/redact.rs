//! Hiding credential-looking values from what people are shown: the serve
//! dashboard, `serve.log`, `latch audit` and anything else that displays a
//! command. It is
//! best effort and can miss things, and says so (`NOTE`). The audit log
//! keeps each command encrypted. Earlier Plow history and Swarm text are masked for judging.

use regex::{Captures, Regex};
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

const MARK: &str = "[redacted]";

/// Hides labelled or recognizably shaped secrets and keeps the words around them.
pub(crate) fn excerpt(text: &str) -> String {
    // The last group of each alternative is the value to hide.
    static RULES: std::sync::LazyLock<[Regex; 3]> = std::sync::LazyLock::new(|| {
        let word = r"(?:\w*pass[ -]?(?:word|phrase)s?|\w*passwd|\w*pwd|pw|(?:api|access|private|\w+_)[ _-]?keys?|\w*secret|\w*token)";
        let label = r"(?:(?:the|an?|your|my|our|his|her|their|its|s|this|that|new|and|or|is|with|use|enter|to|for|by|of|on|at|from|in|door|gate|lock|lock[ -]?box|keypad|alarm|entry|access|garage|wi[ -]?fi|verification|security|log[ -]?in|sign[ -]?in|one[ -]time|confirmation|recovery|backup|authentication|authenticator|unlock|safe|vault|2fa|two[ -]factor|master|reset|bypass|building|apartment|house|cabin|front|back|entrance|digit|secret|pin|otp|cv[vc]2?|pass|key)[ \t-]+codes?|(?:pass|key)codes?|keypad|lock[ -]?box|pin|otp|cvv2?|cvc2?)";
        let account = r"(?:routing|account|acct|iban|ssn|social security)";
        let amount = r"(?:\W*[a-z]{0,3}\p{Sc}\s?\d[\d.,]*[kmb]?|\d+(?:[.,]\d+)*[kmb]?[ \t-]?(?:\p{Sc}|%|percent|dollars?|euros?|pounds?|bucks|usd|eur|gbp|minutes?|hours?|days?|nights?|weeks?|months?|guests?|people|seats?))";
        let about = r"(?:\s+(?:number|no\.?))?(?:[ \t]+(?:for|to|on|at)(?:[ \t]+[\w'’-]+){1,5}?)?";
        let is = r#"["'”*`]*\s*(?:[:=]|\b(?:is|was|are)\b(?:\s+now\b)?\s*:?)[\s*]*"#;
        let pattern = [
            r#"://([^\s/?#]*:[^\s/?#]*)@|[?&#](?:\w*(?:token|secret|password|signature)|(?:api_?)?key|sig|pwd|code|auth)=([^\s&#"'<>]+)"#,
            &format!(r"\W?\b(?P<stays>(?:{word}|{label}|codes?|{account})(?:{about}{is}|\s+){amount})(?:\W|$)"),
            &format!(r#"\b(?:{word}|{label}|codes?)(?:{about}{is}|(?:\s+number)?\s+)["'“`#]*(\d{{3}}[ -]\d{{3}}\b|[^\s,;]*\d[^\s,;]*)|(?:^|[^\w\p{{Sc}}.,-])([\w-]*\d[\w-]*)\s+(?:is|as)\s+(?:your|the|my|our)\s+(?:(?:[\w-]+\s+){{0,3}}?(?:{word}|{label})|codes?)\b|\b([a-z]+)[ \t-]+codes?\b"#),
            &format!(r#"\b{account}(?:{about}{is}|(?:\s+(?:number|no\.?))?\s+)["'“`#]*(\d{{3}}[ -]\d\d[ -]\d{{4}}\b|[a-z]{{2}}\d\d[a-z\d]{{10,}}|\d{{6,}})"#),
            r"^\s*(\d{3}[ -]?\d{3})\s*$|\b(\d{3}-\d\d-\d{4})\b|\b(?P<card>\d{4}(?:[ -]\d{4}){3}|\d{4}[ -]\d{6}[ -]\d{5}|\d{13,19})\b",
            r"\b(?-i:((?:sk-|[sr]k_|AKIA|ASIA|gh[pousr]_|github_pat_|glpat-|xox[abeprs]-|AIza|eyJ)[\w.-]{8,}))|\b(?:bearer|authorization:\s*(?:basic|token))\s+([\w.~+/=-]{8,})",
        ].map(|rule| format!("(?i){rule}"));
        // Kept, except for a known key or bearer token (the last alternative): a match that runs into another clause or a limit, a value of one or two characters,
        // a number under six digits after a `word`, a count after a plural, another kind of code.
        [pattern.join("|"), pattern[5].clone(), format!(r"(?is).\b(?:and|but|limit|(?-i:max))\b.*\n|\n.{{0,2}}$|^{word}(?:{about}{is}|\s+)\W*redacted.*\n\d{{1,5}}$|^(?:\w+[ _-]?(?:word|phrase|key)|(?:[\w-]+[ \t]+){{0,2}}[\w-]*code)s\b.*\n\d[\d.]*[kmb]?$|^\W*redacted\W+codes?\n")].map(|rule| Regex::new(&rule).unwrap())
    });
    let hide = |hit: &Captures| {
        let (all, value) = (hit.get(0).unwrap(), hit.iter().flatten().last().unwrap());
        let closing = |c| ".,;:!?)]}>\"'”’*`".contains(c);
        let secret = value.as_str().trim_end_matches(closing);
        let digits = secret.chars().rev().filter_map(|c| c.to_digit(10));
        let doubled = digits.zip([1, 2].into_iter().cycle()).map(|(d, n)| d * n);
        let checksum = doubled.map(|d| d / 10 + d % 10).sum::<u32>() % 10;
        let stays = hit.name("stays").is_some() || hit.name("card").is_some() && checksum != 0;
        let (mut out, start) = (all.as_str().to_string(), value.start() - all.start());
        out.replace_range(start..start + secret.len(), MARK);
        if stays || RULES[2].is_match(&format!("{out}\n{secret}")) {
            return all.as_str().to_string();
        }
        out
    };
    let text = RULES[0].replace_all(text, hide);
    RULES[1].replace_all(&text, hide).into_owned()
}

/// Withhold credentials and grouped sign-in codes. Mask other
/// digit-bearing words before sending chat history for judgment.
pub(crate) fn history_text(text: &str) -> Option<String> {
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
    let mut money = false;
    for mut part in text.split_inclusive(|c: char| c.is_alphabetic() || currency.contains(&c)) {
        if money {
            part = part.trim_start_matches(|c: char| c.is_numeric() || matches!(c, ',' | '.'));
        }
        money = part.ends_with(currency);
        if part.matches(char::is_numeric).count() >= 4 {
            return None;
        }
    }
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
            out.push_str(part);
        }
    }
    Some(out)
}

/// Credential-looking argv for display only; never use this to run or judge a command.
pub fn argv(argv: &[String]) -> Vec<String> {
    mask(argv, true)
}

fn mask(argv: &[String], command: bool) -> Vec<String> {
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

    /// `⟦value⟧` marks what must be hidden; a row without it stays as it is.
    #[test]
    fn an_excerpt_hides_the_secret_and_keeps_the_rest() {
        for row in [
            // Passwords, keys, tokens and codes: a value with a digit after its label.
            "Password: ⟦Example!1⟧. Never more than 500 dollars.",
            "password = ⟦example1⟧, stop at 500",
            "The password is now ⟦example1⟧",
            "Wifi password\n⟦example1⟧\nPay Jo 1200",
            r#"{"password":"⟦example1⟧","limit":500}"#,
            "password:⟦example1⟧,limit:500",
            "password for the guest wifi for Max is ⟦example1⟧",
            "password ⟦example1⟧ then pay 1200",
            "**API key:** ⟦example-only-1⟧, 3 seats",
            "MY_TOKEN=⟦example1⟧ for order 78541",
            "Door code: ⟦0000⟧. Pay 1200 on 2027-01-04.",
            "The gate code is ⟦0000#⟧, arrive at 1530",
            "Lock code for unit 1200 is ⟦0000⟧",
            "Keypad: ⟦0000⟧",
            "PIN ⟦0000⟧ and never over 2000",
            "code ⟦0000⟧ $500 max",
            "Sign-in code\n⟦000 000⟧",
            "one-time code = \"⟦A0B0C0⟧\"",
            "⟦000000⟧ is your Example verification code. Limit 4000",
            "Use ⟦000000⟧ as the code, pay 1200",
            "⟦000000⟧",
            "⟦000-000⟧",
            "Door code: ⟦0000⟧. Max 2 guests",
            "Door code: ⟦0000⟧, 500 dollars max",
            "Sign-in code ⟦000000⟧\nmax 3 days",
            // A code of its own, after a small word, or of a secret kind.
            "Meet Jo at 1530, code ⟦0000⟧ max 500",
            "Zip 94110 and code ⟦0000⟧",
            "Garage code ⟦0000⟧ per the host, 300 per night",
            "The secret code is ⟦0000⟧, Jo's code is ⟦1111⟧",
            "⟦0000⟧ is the new door code, 94110 is the zip code",
            "Zip code: 94110, wi-fi code: ⟦0000⟧",
            "Recovery code: ⟦11112222⟧, backup code ⟦A0B0⟧, safe code ⟦0000⟧",
            "Master code ⟦0000⟧, reset code ⟦1111⟧, bypass code ⟦2222⟧, lock box: ⟦3333⟧",
            "Your 4-digit code is ⟦0000⟧, cabin code ⟦1111⟧, entrance code ⟦2222⟧",
            "Unlock code ⟦0000⟧, the vault code is ⟦1111⟧, 2FA code ⟦000000⟧",
            "⟦000000⟧ is your two-factor code, authenticator code: ⟦111111⟧",
            // Card security, bank and identity numbers.
            "CVV: ⟦000⟧, max 500",
            "Routing number is ⟦000000000⟧ and account number ⟦0000000000⟧",
            "IBAN: ⟦XX00EXAMPLE0000000000⟧",
            "Social security number is ⟦000 00 0000⟧",
            "It's ⟦000-00-0000⟧, pay 900",
            // By shape.
            "Use ⟦4242 4242 4242 4242⟧ 12/30, never over 500",
            "Use ⟦4242424242424242⟧",
            "Here: ⟦sk-example-only-0000⟧ for 2 seats",
            "API key for the limit check is ⟦sk-example-only-0000⟧, stop at 500",
            "Access token for test and prod: ⟦ghp_example0000⟧. Max 2 seats",
            "Password for ⟦sk-example-only-0000⟧ is ⟦example1⟧",
            "Authorization: Bearer ⟦example.only⟧",
            "https://x.test/a?token=⟦example⟧&count=500",
            "https://⟦user:example⟧@x.test/a",
            // Amounts and limits stay, also right after a label.
            "API key: $500 max",
            "API key: \\$500 max",
            "Password: US$1,250.50/month",
            "Code is 250,000 € at most",
            "Key code: 500k€",
            "token 500 dollars max",
            "Account: 1000000 dollars",
            "Token: 500 max",
            "PIN 1200 people at most",
            "The code is 250 percent",
            "password 120 days",
            "Zip code 94110, area code: 415",
            "94110 is the zip code",
            "Jo says 94110 is the postal code",
            "Promo code: SAVE20, error code 500",
            "Tracking code is 1Z0000",
            "The code for Jo and the price is 5000",
            "5000 is your limit for the code",
            "5000 is the max per code",
            // A number under six digits after a password, key, token or secret stays.
            "Token: 500 max, 2 seats",
            "API key: 12345. Password: ⟦1234-abcd⟧",
            "Secret: 12345, password: ⟦123456⟧",
            // After a plural, a number is a count.
            "Door codes: 4821, PINs 4821, tokens 500000",
            "API keys: 1000000, backup codes: 500k",
            "Passwords: ⟦example1⟧, door codes: ⟦A0B0⟧",
            // Every other kind of code stays.
            "Booking code: 123456, the dress code is B52",
            "Zip-code 94110, country code 049",
            // Ordinary sentences stay word for word.
            "Password: never share it, stop at 500",
            "The password is still the same. Only pay Jo.",
            "API key: do not use it over 500 dollars",
            "The secret is out, cancel order 78541",
            "Reset the password\nPay Jo 1200",
            "Forgot my passphrase\nStop",
            "Code: stop everything until 5pm",
            "The code for Jo is fine, limit is 5000",
            "Token: only for the 3 seats",
            "Never more than 500 dollars. Stop at 1,250 or €900.",
            "Order 4242424242424241 on 2027-01-04 at 15:30",
            "Call +1 (555) 010-0000, 12 Example St, order 78541",
            "https://docs.test/d/0aB1cD2eF3gH4iJ5kL6mN7oP8qR9sT0uV1wX/edit?gid=0",
            "Bring the code to 1200 Example St",
            "Account ending 0000 pays 1200",
        ] {
            let raw = row.replace(['⟦', '⟧'], "");
            let kept: Vec<&str> = row.split(['⟦', '⟧']).step_by(2).collect();
            assert_eq!(excerpt(&raw), kept.join(MARK), "{raw}");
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
