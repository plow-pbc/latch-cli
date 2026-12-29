//! What an agent is shown of a page: the elements on screen, at most
//! `SHOWN` of them, and the frames they are in, each frame's address cut
//! short. The answer says how many were left out and how to list them all.
//!
//! Only the display is cut. The snapshot keeps every element it read, so
//! the ref of one left out works as soon as `observe --all` (or a scroll
//! and an `observe`) shows it; the audit, the gatekeeper and reservations
//! read full addresses from the page, never from this.
//!
//! A card number a session filled is shown to the gatekeeper and the
//! decision model by its last four digits only, and any other secret not at
//! all (`mask_filled`), wherever the page put it. The agent's answers are not masked: latch
//! keeps a filled value out of its reads of the field it went into, and
//! what the site shows of it elsewhere is the site's.

use serde_json::{Map, Value, json};

use super::cdp::SEPARATORS;

/// The most elements one answer shows. A heavy page reads
/// the 200 a snapshot holds, about 18 KB of JSON, of which 24 are on
/// screen; 60 leaves room for a denser screen at about 6 KB.
pub const SHOWN: usize = 60;
/// The longest frame address shown, in characters.
const URL_CHARS: usize = 80;

/// Bounds the pages in `value`, an answer or an error's details, at the
/// two places latch puts one: the answer itself (`open`, `observe`,
/// `goto`, `tab`, a stale ref's error) and its `page` (a plan, a wait, a
/// handoff, a fill's error). Nothing else is touched: an `eval`'s value is
/// the page's own, whatever its keys.
pub fn bound(value: &mut Value) {
    if let Some(answer) = value.as_object_mut() {
        if is_page(answer) {
            page(answer);
        }
        if let Some(inner) = answer.get_mut("page").and_then(Value::as_object_mut)
            && is_page(inner)
        {
            page(inner);
        }
    }
}

fn is_page(object: &Map<String, Value>) -> bool {
    object.get("snapshot").is_some_and(Value::is_string)
        && object.get("elements").is_some_and(Value::is_array)
}

fn page(page: &mut Map<String, Value>) {
    let Some(Value::Array(elements)) = page.remove("elements") else {
        return;
    };
    let total = elements.len();
    let shown: Vec<Value> = elements
        .into_iter()
        .filter(|element| element["offscreen"] != true)
        .take(SHOWN)
        .collect();
    let left_out = total - shown.len();
    let mut frames_left_out = 0;
    if let Some(Value::Array(frames)) = page.remove("frames") {
        let used = |frame: &Value| {
            frame["frame"] == "f0"
                || shown
                    .iter()
                    .any(|element| element["frame"] == frame["frame"])
        };
        let (kept, dropped): (Vec<Value>, Vec<Value>) = frames.into_iter().partition(used);
        frames_left_out = dropped.len();
        let kept: Vec<Value> = kept
            .into_iter()
            .map(|mut frame| {
                if let Some(url) = frame["url"].as_str() {
                    frame["url"] = json!(short(url));
                }
                frame
            })
            .collect();
        if kept.len() > 1 {
            page.insert("frames".into(), json!(kept));
        }
    }
    page.insert("elements".into(), json!(shown));
    let mut omitted = Vec::new();
    if left_out > 0 {
        omitted.push(format!(
            "{} (off screen, or past the first {SHOWN})",
            count(left_out, "element")
        ));
    }
    if frames_left_out > 0 {
        omitted.push(format!(
            "{} with none of them shown",
            count(frames_left_out, "frame")
        ));
    }
    if !omitted.is_empty() {
        page.insert(
            "omitted".into(),
            json!(format!(
                "{} left out; `latch browser observe --all` lists every one",
                omitted.join(" and ")
            )),
        );
    }
}

fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// An address for display: without its query, fragment or `;` parameters,
/// and at most `URL_CHARS` long, `…` where it was cut.
fn short(url: &str) -> String {
    let bare = url.split(['?', '#', ';']).next().unwrap_or(url);
    let mut shown: String = bare.chars().take(URL_CHARS - 1).collect();
    if shown.len() < url.len() {
        shown.push('…');
    }
    shown
}

/// A value a session filled that is never sent whole to a model.
#[derive(Clone, Debug, PartialEq)]
pub enum Filled {
    /// A card's number, digits only: shown by its last four digits.
    Card(String),
    /// Any other secret (a password, a code, an SSN): not shown at all.
    Secret(String),
}

impl Filled {
    /// What to look for, what stands for it, and what beside whitespace a
    /// page may set its characters apart by: only a number's (a card's, or a
    /// secret written with digits, spaces and dashes alone).
    fn sought(&self) -> (Vec<char>, String, &[char]) {
        let (Filled::Card(value) | Filled::Secret(value)) = self;
        let digits: Vec<char> = value.chars().filter(char::is_ascii_digit).collect();
        let text: Vec<char> = value.chars().filter(|c| !c.is_whitespace()).collect();
        match self {
            Filled::Card(number) => {
                let last = &number[number.len().saturating_sub(4)..];
                (digits, format!("•••• {last}"), SEPARATORS)
            }
            Filled::Secret(_)
                if !digits.is_empty() && text.iter().all(|c| c.is_ascii_digit() || *c == '-') =>
            {
                (digits, HIDDEN.into(), &['-'])
            }
            Filled::Secret(_) => (text, HIDDEN.into(), &[]),
        }
    }

    /// The value as it reads inside quotes, where that differs: a control's
    /// name and a field's value reach a model quoted, `"` and `\` escaped.
    fn quoted(&self) -> Vec<char> {
        let (Filled::Card(value) | Filled::Secret(value)) = self;
        let quoted = format!("{value:?}");
        let inside = &quoted[1..quoted.len() - 1];
        let differs = inside != value;
        inside
            .chars()
            .filter(|c| differs && !c.is_whitespace())
            .collect()
    }
}

const HIDDEN: &str = "••••";

/// How much of `sought` `text` shows from `at` on: where that ends, and how
/// many of its characters it is. Whitespace may stand between any two: the
/// page's reader puts a space between elements, and a field may add or drop
/// its own.
fn shows(text: &[char], at: usize, sought: &[char], marks: &[char]) -> (usize, usize) {
    let mut end = at;
    for (n, c) in sought.iter().enumerate() {
        let apart = |t: &&char| n > 0 && (t.is_whitespace() || marks.contains(t));
        let next = end + text[end..].iter().take_while(apart).count();
        if text.get(next) != Some(c) {
            return (end, n);
        }
        end = next + 1;
    }
    (end, sought.len())
}

/// Every string in `value` with each value in `filled` masked (`masked`).
pub fn mask_filled(value: &mut Value, filled: &[Filled]) {
    match value {
        Value::String(text) => *text = masked(text, filled),
        Value::Array(values) => values.iter_mut().for_each(|v| mask_filled(v, filled)),
        Value::Object(values) => values.values_mut().for_each(|v| mask_filled(v, filled)),
        _ => {}
    }
}

/// A page's `lines` masked as one text, since a page may break a value over
/// them. Each stays a line of its own, in its place.
pub fn mask_lines(lines: &mut Value, filled: &[Filled]) {
    let text = super::core::strings(lines).join("\n");
    if !text.is_empty() {
        *lines = masked(&text, filled).split('\n').collect();
    }
}

/// How many of a card's digits in a row are masked wherever they stand: a
/// page, or latch cutting it to size, may break the number anywhere.
const PIECE: usize = 6;
/// How many bytes of a value's start tell it from other text cut there.
const CUT: usize = 4;

/// `text` with each value in `filled` it shows put out of sight: a card's
/// number as `•••• 4242`, anything else, and a part of one (`PIECE`, or `CUT`
/// or more before a `…`), as `••••`. Values that overlap go as one `••••`,
/// since a card's last four digits could show the other. The text around
/// them stays.
pub fn masked(text: &str, filled: &[Filled]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut found: Vec<(usize, usize, String)> = Vec::new();
    for value in filled {
        let (sought, label, marks) = value.sought();
        for (sought, marks) in [(sought, marks), (value.quoted(), &[][..])] {
            let mut whole = Vec::new();
            let mut parts = Vec::new();
            for at in 0..chars.len() {
                let (end, n) = shows(&chars, at, &sought, marks);
                let start: usize = sought[..n].iter().map(|c| c.len_utf8()).sum();
                if n == sought.len() && end > at {
                    whole.push((at, end, label.clone()));
                } else if start >= CUT && chars.get(end) == Some(&'…') {
                    parts.push((at, end, HIDDEN.into()));
                }
                if matches!(value, Filled::Card(_)) {
                    parts.extend((0..sought.len()).filter_map(|from| {
                        let (end, n) = shows(&chars, at, &sought[from..], marks);
                        (n >= PIECE).then(|| (at, end, HIDDEN.into()))
                    }));
                }
            }
            parts.retain(|(at, end, _)| !whole.iter().any(|(a, e, _)| at < e && a < end));
            found.extend(whole.into_iter().chain(parts));
        }
    }
    found.sort_by_key(|(at, end, _)| (*at, std::cmp::Reverse(*end)));
    let mut merged: Vec<(usize, usize, String)> = Vec::new();
    for (at, end, shown) in found {
        match merged.last_mut() {
            Some(last) if at < last.1 => (last.1, last.2) = (end.max(last.1), HIDDEN.into()),
            _ => merged.push((at, end, shown)),
        }
    }
    let (mut out, mut from) = (String::new(), 0);
    for (at, end, shown) in merged {
        out.extend(&chars[from..at]);
        out.push_str(&shown);
        for _ in chars[at..end].iter().filter(|c| **c == '\n') {
            out.push_str("\n••••");
        }
        from = end;
    }
    out.extend(&chars[from..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_number_shows_as_its_last_four_as_a_site_prints_it() {
        let cards = [Filled::Card("4242424242424242".into())];
        let mut answer = json!({
            "lines": ["Paid with 4242 4242 4242 4242.", "Card 4242-4242-4242-4242 or 4242424242424242"],
            "elements": [{"value": "4242424242424242 04/31"}],
            "order": "Order 1234567890123, total $10.00",
            "total": "Total $10.00\n\n4242 4242 4242 4242",
        });
        mask_filled(&mut answer, &cards);
        assert_eq!(
            answer,
            json!({
                "lines": ["Paid with •••• 4242.", "Card •••• 4242 or •••• 4242"],
                "elements": [{"value": "•••• 4242 04/31"}],
                "order": "Order 1234567890123, total $10.00",
                "total": "Total $10.00\n\n•••• 4242",
            })
        );
    }

    #[test]
    fn a_number_shorter_than_four_digits_is_masked_whole() {
        assert_eq!(
            masked("Order 123", &[Filled::Card("123".into())]),
            "Order •••• 123"
        );
    }

    #[test]
    fn values_that_overlap_are_cut_short_or_are_respaced_leave_none_of_themselves() {
        let card = |number: &str| Filled::Card(number.into());
        let secret = |value: &str| Filled::Secret(value.into());
        let nested = [secret("hunter"), secret("hunter two")];
        let ones = [secret("4111 11"), card("4111111111111111")];
        let word = [secret("1111example"), card("4111111111111111")];
        let label = [secret("Visa 4111"), card("4111111111111111")];
        let code = [secret("424"), card("4242424242424242")];
        let spaced = [secret("correct  horse\n")];
        let quotes = [secret(r#"a"b\c"#)];
        for (filled, text, shown) in [
            (&nested[..], "Password hunter two", "Password ••••"),
            (&nested, "Password hunter t…", "Password ••••…"),
            (&ones, "Card 4111 1111 1111 1111", "Card ••••"),
            (
                &ones,
                "Card 4111\u{a0}1111\u{a0}1111\n1111",
                "Card ••••\n••••",
            ),
            (&ones[1..], "Card 4111.1111/1111.1111", "Card •••• 1111"),
            (&ones, "Card 4111 1111 1111 111…", "Card ••••…"),
            (
                &ones,
                "\"Card 4111-1111-…\" — in: 7",
                "\"Card ••••-…\" — in: 7",
            ),
            // A part of it, wherever the page or latch broke it.
            (&ones[1..], "Card 4111 1111", "Card ••••"),
            (&ones[1..], "111111.1111, 2 left", "••••, 2 left"),
            // Too little of the card's start to tell from a price.
            (&ones, "Total $411…", "Total $411…"),
            (
                &[secret("12 - 34")],
                "Code 12 - 34, or 1234",
                "Code ••••, or ••••",
            ),
            (&code, "4242 4242 4242 4242, code 424", "••••, code ••••"),
            // Digits just before the number, in one run with it.
            (&code, "2 4242 4242 4242 4242", "2 ••••"),
            // A word that starts as the card ends, or ends as it starts.
            (&word, "Card 411111111111111…", "Card ••••…"),
            (&label, "Visa 4111 1111 1111 1111", "••••"),
            // As the page's reader, and a single-line field, respell it.
            (&spaced, "Hi correct horse!", "Hi ••••!"),
            (&spaced, "Hi correct  horse", "Hi ••••"),
            (&spaced, "Hi correct ho…", "Hi ••••…"),
            (&[secret("two\nlines")], "twolines", "••••"),
            (&nested, "Password hun ter", "Password ••••"),
            // A card's last four alone stay readable.
            (&code[1..], "Visa ending in 4242", "Visa ending in 4242"),
            (
                &code[1..],
                "4242 (ending), order 13371337",
                "4242 (ending), order 13371337",
            ),
            (
                &code[1..],
                "•••• 4242, expires 04/31",
                "•••• 4242, expires 04/31",
            ),
            (&[secret("ééérest")], "It is ééé…", "It is ••••…"),
            (&[secret("--------")], "It is --------.", "It is ••••."),
            // Quoted, as a control's name and a field's value are.
            (&quotes, r#"button "Copy a\"b\\c""#, "button \"Copy ••••\""),
            (&quotes, r#"Copy a"b\c"#, "Copy ••••"),
            (
                &[secret("two\nlines")],
                r#"value "two\nlines""#,
                "value \"••••\"",
            ),
        ] {
            assert_eq!(masked(text, filled), shown, "{text}");
        }
    }

    #[test]
    fn a_value_broken_over_a_pages_lines_is_masked_and_the_lines_keep_their_places() {
        let filled = [
            Filled::Secret("hunter two".into()),
            Filled::Card("4242424242424242".into()),
        ];
        let mut lines = json!([
            "$12",
            "3 items",
            "Password hun",
            "ter two!",
            "4242",
            "4242",
            "4242",
            "4242",
            "Pay"
        ]);
        mask_lines(&mut lines, &filled);
        assert_eq!(
            lines,
            json!([
                "$12",
                "3 items",
                "Password ••••",
                "••••!",
                "•••• 4242",
                "••••",
                "••••",
                "••••",
                "Pay"
            ])
        );
    }

    #[test]
    fn an_identity_secret_shows_not_at_all_however_a_site_prints_it() {
        let filled = [
            Filled::Secret("078-05-1120".into()),
            Filled::Secret("X1234567".into()),
        ];
        let mut answer = json!({
            "lines": ["SSN 078-05-1120, or 078 05 1120, or 078051120", "Passport X1234567."],
            "order": "Order 1234567890123",
        });
        mask_filled(&mut answer, &filled);
        assert_eq!(
            answer,
            json!({
                "lines": ["SSN ••••, or ••••, or ••••", "Passport ••••."],
                "order": "Order 1234567890123",
            })
        );
        // Two in one run of digits, the later-filled first: both go.
        let filled = [
            Filled::Secret("111-22-3333".into()),
            Filled::Secret("444-55-6666".into()),
        ];
        assert_eq!(
            masked("IDs 444 55 6666 111 22 3333", &filled),
            "IDs •••• ••••"
        );
    }

    #[test]
    fn a_page_shows_its_on_screen_elements_and_their_frames_and_says_what_it_left_out() {
        let mut elements: Vec<Value> = (1..=3)
            .map(|n| json!({"ref": format!("e{n}"), "role": "link", "name": "On"}))
            .collect();
        elements.push(json!({"ref": "e4", "role": "button", "name": "Pay", "frame": "f2"}));
        elements.push(json!({"ref": "e5", "role": "link", "name": "Footer", "offscreen": true}));
        elements.push(
            json!({"ref": "e6", "role": "link", "name": "Ad", "frame": "f1", "offscreen": true}),
        );
        let ad = format!(
            "https://ads.example/activityi;src=1;ord={}?x=1",
            "9".repeat(300)
        );
        let mut answer = json!({
            "snapshot": "o2",
            "url": "https://shop.example/cart?step=2",
            "elements": elements,
            "frames": [
                {"frame": "f0", "origin": "https://shop.example", "url": "https://shop.example/cart?step=2"},
                {"frame": "f1", "origin": "https://ads.example", "parent": "f0", "url": ad},
                {"frame": "f2", "origin": "https://pay.example", "parent": "f0", "url": "https://pay.example/card"},
            ],
        });
        bound(&mut answer);
        let refs: Vec<&str> = answer["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["ref"].as_str().unwrap())
            .collect();
        assert_eq!(refs, ["e1", "e2", "e3", "e4"]);
        // The payment frame stays, named as before; the ad frame, with no
        // element shown, is counted, not listed.
        assert_eq!(
            answer["frames"],
            json!([
                {"frame": "f0", "origin": "https://shop.example", "url": "https://shop.example/cart…"},
                {"frame": "f2", "origin": "https://pay.example", "parent": "f0", "url": "https://pay.example/card"},
            ])
        );
        // The page's own address is not a display copy: it stays whole.
        assert_eq!(answer["url"], "https://shop.example/cart?step=2");
        let omitted = answer["omitted"].as_str().unwrap();
        assert!(omitted.starts_with("2 elements"), "{omitted}");
        assert!(omitted.contains("and 1 frame with none"), "{omitted}");
        assert!(omitted.contains("observe --all"), "{omitted}");
    }

    #[test]
    fn at_most_shown_elements_and_nothing_said_when_nothing_is_left_out() {
        let many: Vec<Value> = (1..=SHOWN + 5)
            .map(|n| json!({"ref": format!("e{n}"), "role": "link", "name": "x"}))
            .collect();
        let mut answer = json!({"page": {"snapshot": "o1", "elements": many}});
        bound(&mut answer);
        assert_eq!(answer["page"]["elements"].as_array().unwrap().len(), SHOWN);
        assert!(
            answer["page"]["omitted"]
                .as_str()
                .unwrap()
                .starts_with("5 elements")
        );

        let mut small = json!({"snapshot": "o1", "elements": [{"ref": "e1"}], "frames": [{"frame": "f0", "url": "about:blank"}, {"frame": "f1", "url": "about:blank"}]});
        bound(&mut small);
        assert!(small.get("omitted").is_some(), "the empty frame is counted");
        let mut whole = json!({"snapshot": "o1", "elements": [{"ref": "e1"}]});
        bound(&mut whole);
        assert_eq!(
            whole,
            json!({"snapshot": "o1", "elements": [{"ref": "e1"}]})
        );
    }

    #[test]
    fn only_latchs_own_page_places_are_bounded() {
        let offscreen = json!([{"ref": "e1", "offscreen": true}]);
        // An eval's value, or anything else an answer carries, is left as
        // it is, whatever its keys.
        let mut answer = json!({
            "value": {"snapshot": "mine", "elements": offscreen},
            "stop": {"page": {"snapshot": "o1", "elements": offscreen}},
        });
        let before = answer.clone();
        bound(&mut answer);
        assert_eq!(answer, before);
        // The answer itself, and its `page`.
        let mut answer = json!({"snapshot": "o1", "elements": offscreen,
                                "page": {"snapshot": "o2", "elements": offscreen}});
        bound(&mut answer);
        assert_eq!(answer["elements"], json!([]));
        assert_eq!(answer["page"]["elements"], json!([]));
    }

    #[test]
    fn a_short_address_is_cut_at_its_query_or_length() {
        assert_eq!(short("about:blank"), "about:blank");
        assert_eq!(short("https://a.example/x?y=1"), "https://a.example/x…");
        assert_eq!(short("https://a.example/p;q=1"), "https://a.example/p…");
        let long = format!("https://a.example/{}", "z".repeat(200));
        assert_eq!(short(&long).chars().count(), URL_CHARS);
        assert!(short(&long).ends_with('…'));
    }
}
