//! Paying with a saved card, end to end through the host's fill path: a
//! card saved with no sites, on a shop it was never tied to, into the
//! card forms checkouts have (the shop's own fields, with and without
//! hints; a provider's hosted fields, each its own frame on another site,
//! under the shop's own Pay button; a number in four boxes and the expiry
//! as two lists), and what an agent can read of the number afterwards.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{AMEX, CVV, Harness, NUMBER, find, item, latch, site, test_state};
use crate::browser::host::Browsers;
use crate::failure::Failure;
use crate::vault::host::Vault;
use crate::vault::item::CARD;
use crate::vault::store::Backend;

conformance!(
    a_card_with_no_sites_pays_on_any_shop,
    a_card_fills_a_providers_hosted_fields,
    a_card_fills_split_boxes_and_expiry_lists,
    a_card_saved_with_spaces_fills_by_its_digits,
    a_card_with_no_expiry_fills_nothing_and_says_what_it_lacks,
    a_card_with_no_code_fills_only_where_the_page_asks_for_none,
    a_hosted_checkout_takes_a_number_however_it_was_saved,
    a_two_digit_year_field_gets_two_digits,
    an_amex_number_in_four_boxes_of_four_says_it_does_not_split,
    a_field_that_clears_itself_says_what_happened_and_what_was_filled,
    a_card_pays_after_a_script_on_the_shop,
    a_card_is_protected_until_submit_and_what_the_shop_shows_after_is_its_own,
    a_redrawn_number_field_does_not_show_its_value,
    a_number_field_the_page_makes_a_button_is_not_named_by_the_number,
    a_card_in_its_fields_shows_blank_in_pictures_until_pay,
    a_card_stays_in_its_fields_until_its_page_goes,
    a_card_does_not_come_back_with_the_back_button,
    leaving_a_page_sends_it_no_event,
    a_slow_or_late_submit_still_sends_the_whole_card,
    stress_reads_a_tab_as_it_commits,
    a_page_that_takes_the_blanking_off_gets_no_picture,
    a_click_says_what_the_page_marks_and_when_it_changed_nothing,
    a_button_is_named_by_the_text_a_person_sees,
);

/// What the shop's `/pay` says when the test card arrived whole.
const PAID: &str = "number ok, expiry ok (04 / 31), cvv ok, name Ada Lovelace";

/// A harness on a shop (`https://www.merchant.example`) with a payment
/// provider beside it (`https://js.processor.example`, its port the
/// second value), and the vault's one card, saved with no sites.
async fn shop(engine: &str) -> (Harness, String, String, u16, impl Sized) {
    let (dir, state, area) = test_state(engine);
    let vault = Vault::new(state.clone());
    let card = vault
        .with(|s| {
            s.add(item(
                CARD,
                "Plow card",
                &[],
                &[
                    ("cardholder name", "Ada Lovelace"),
                    ("number", NUMBER),
                    ("expiry month", "4"),
                    ("expiry year", "2031"),
                    ("code", CVV),
                ],
            ))
        })
        .unwrap();
    let (pages, processor) = (site(), site());
    let local = format!("http://127.0.0.1:{pages}");
    let mut browsers = Browsers::new(state, vault, super::super::HEADLESS);
    browsers.test = Some((
        latch(),
        vec![
            (local.clone(), "https://www.merchant.example".into()),
            (
                format!("http://localhost:{processor}"),
                "https://js.processor.example".into(),
            ),
        ],
    ));
    // The agent presses Pay itself, a click the decision model judges.
    browsers.provider = Some(Arc::new(super::super::Calm));
    let h = Harness::start(browsers, engine).await;
    (h, card.item, local, processor, (dir, area))
}

impl Harness {
    /// A card fill as an agent makes one: the fill, which presses nothing,
    /// then the agent's own click on `press` (Pay). Answers the fill's.
    async fn pay(&mut self, mut args: Value) -> Result<Value, Failure> {
        let press = args
            .as_object_mut()
            .and_then(|args| args.remove("press"))
            .and_then(|press| press.as_str().map(str::to_string))
            .expect("the Pay button to press");
        let (filled, _) = self.gated_fill(args).await;
        let filled = filled?;
        assert_eq!(filled["submitted"], false, "{filled}");
        println!("filled: {filled}");
        self.click(&press).await?;
        Ok(filled)
    }

    /// latch's suggestion for `item` on the page now, and its `pay` button
    /// for the agent to press.
    async fn paying(&mut self, item: &str, pay: &str) -> Value {
        let mut args = self.suggested(item).await;
        let page = self.call("observe", json!({})).await.unwrap();
        args["press"] = json!(find(&page, "button", pay));
        args
    }

    /// The agent's own click on `target`, as a plan of one step.
    pub(super) async fn click(&mut self, target: &str) -> Result<Value, Failure> {
        let step = format!("click {target}");
        let request = format!("r-click-{}", self.shown.len());
        self.call(
            "do",
            json!({"request": request,
                   "plan": {"steps": [crate::browser::plan::short_step(&step).unwrap()]}}),
        )
        .await
    }

    /// Whether the card's number or code reached anything the agent or
    /// the audit was shown, however the page spaced the number.
    fn saw_the_card(&self) -> bool {
        let everything = self.shown.join("\n");
        everything.replace([' ', '-'], "").contains(NUMBER) || everything.contains(CVV)
    }
}

async fn a_card_with_no_sites_pays_on_any_shop(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;

    // The shop's own form, with its hints: latch lists the card and
    // suggests its mapping; the agent presses Pay itself.
    h.call("open", json!({"url": format!("{local}/checkout.html")}))
        .await
        .unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    println!("shop's own form: fill {}", observed["fill"]);
    let listed = &observed["fill"]["items"][0];
    assert_eq!(
        (listed["item"].as_str(), listed["kind"].as_str()),
        (Some(card.as_str()), Some("card"))
    );
    let args = h.paying(&card, "Pay").await;
    let paid = h.pay(args).await.unwrap();
    println!("paid: {paid}");
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");

    // The same form with no hints: nothing is suggested, and the agent's
    // own mapping pays.
    h.call(
        "open",
        json!({"url": format!("{local}/checkout.html?bare")}),
    )
    .await
    .unwrap();
    let bare = h.call("observe", json!({})).await.unwrap();
    assert_eq!(bare["fill"]["suggestions"], json!([]), "{}", bare["fill"]);
    let fields = json!([
        ["cardholder name", [find(&bare, "textbox", "Name on card")]],
        ["number", [find(&bare, "textbox", "Card number")]],
        ["expiry", [find(&bare, "textbox", "Expiry")]],
        ["cvv", [find(&bare, "textbox", "CVV")]],
    ]);
    let press = find(&bare, "button", "Pay");
    h.pay(json!({"item": card, "fields": fields, "press": press}))
        .await
        .unwrap();
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");

    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

async fn a_card_fills_a_providers_hosted_fields(engine: &str) {
    let (mut h, _, local, processor, _keep) = shop(engine).await;
    // Kept with spaces, as an older latch did; the provider's fields format
    // the number and expiry as they are typed.
    let card = add_as_stored(&h, "Spaced card", " 4242 4242 4242 4242");
    h.call(
        "open",
        json!({"url": format!("{local}/card-elements.html?frame={processor}")}),
    )
    .await
    .unwrap();
    // latch suggests the fields across the frames, but no button: Pay is in
    // another document than the fields. The agent names it.
    let observed = h.call("observe", json!({})).await.unwrap();
    println!("hosted fields: fill {}", observed["fill"]);
    let suggestion = observed["fill"]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["item"] == card.as_str())
        .unwrap()
        .clone();
    assert_eq!(suggestion["press"], Value::Null);
    assert_eq!(
        suggestion["frames"],
        json!([
            "https://www.merchant.example",
            "https://js.processor.example"
        ])
    );
    let paid = h
        .pay(
            json!({"item": card, "suggested": suggestion["id"], "snapshot": observed["snapshot"],
                    "press": find(&observed, "button", "Pay $10.00")}),
        )
        .await
        .unwrap();
    // In the order the provider's frames came, which varies.
    let mut fields = filled(&paid);
    fields.sort();
    assert_eq!(fields, ["cardholder name", "code", "expiry", "number"]);
    h.call("wait", json!({"text": "payment:", "within": 5}))
        .await
        .unwrap();
    let page = h.text().await;
    println!("the provider answered: {page}");
    assert!(page.contains(PAID), "{page}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

async fn a_card_fills_split_boxes_and_expiry_lists(engine: &str) {
    let (mut h, _, local, _, _keep) = shop(engine).await;
    // Kept with spaces, as an older latch did: its digits split.
    let card = add_as_stored(&h, "Spaced card", " 4242 4242 4242 4242");
    let checkout = h
        .call("open", json!({"url": format!("{local}/card-split.html")}))
        .await
        .unwrap();
    println!("split form: fill {}", checkout["fill"]);
    let boxes: Vec<String> = (1..=4)
        .map(|n| find(&checkout, "textbox", &format!("Card number {n}")))
        .collect();
    let fields = json!([
        [
            "cardholder name",
            [find(&checkout, "textbox", "Name on card")]
        ],
        ["number", boxes],
        ["expiry month", [find(&checkout, "combobox", "Month")]],
        ["expiry year", [find(&checkout, "combobox", "Year")]],
        ["cvv", [find(&checkout, "textbox", "CVC")]],
    ]);
    let press = find(&checkout, "button", "Pay $10.00");
    let paid = h
        .pay(json!({"item": card, "fields": fields, "press": press}))
        .await
        .unwrap();
    println!("paid: {paid}");
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

/// A script the agent ran on the shop earlier in the session (one the
/// gatekeeper let through, as page work) does not keep the card out: a
/// card fills under the same protections as a password.
async fn a_card_pays_after_a_script_on_the_shop(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    h.call("open", json!({"url": format!("{local}/checkout.html")}))
        .await
        .unwrap();
    h.call("eval", json!({"script": "window.scrollTo(0, 0); 1"}))
        .await
        .unwrap();
    let args = h.paying(&card, "Pay").await;
    h.pay(args).await.unwrap();
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

/// latch protects a card until its form is submitted: what the shop shows
/// of it afterwards is the shop's, and the agent reads it as it is.
async fn a_card_is_protected_until_submit_and_what_the_shop_shows_after_is_its_own(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let checkout = h
        .call("open", json!({"url": format!("{local}/card-echo.html")}))
        .await
        .unwrap();
    // While a value latch filled is in a field, no script runs, as for a
    // password: here the expiry, filled with no press.
    let (filled, _) = h
        .gated_fill(
            json!({"item": card, "fields": [["expiry", [find(&checkout, "textbox", "Expiry")]]]}),
        )
        .await;
    assert_eq!(filled.unwrap()["submitted"], false);
    let refused = h.call("eval", json!({"script": "1"})).await.unwrap_err();
    assert_eq!(refused.code, "secret_on_page");

    // That script never ran: the card still pays on the shop.
    let args = h.paying(&card, "Pay $10.00").await;
    h.pay(args).await.unwrap();
    // Once the page was submitted and its fields are empty, scripts run,
    // and the shop's confirmation is read as the shop wrote it.
    h.call("eval", json!({"script": "document.title"}))
        .await
        .unwrap();
    let page = h.text().await;
    println!("the shop's confirmation, as the agent reads it: {page:?}");
    assert!(
        page.contains("Paid $10.00 with card 4242 4242 4242 4242"),
        "{page}"
    );
    h.call("close", json!({})).await.ok();
}

/// A field the page turns into a button once it holds the number would
/// be named by its value: a field latch filled never is.
async fn a_number_field_the_page_makes_a_button_is_not_named_by_the_number(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let checkout = h
        .call(
            "open",
            json!({"url": format!("{local}/card-to-button.html")}),
        )
        .await
        .unwrap();
    let number = find(&checkout, "textbox", "Card number");
    let (filled, _) = h
        .gated_fill(json!({"item": card, "fields": [["number", [number]]]}))
        .await;
    println!("filled: {filled:?}");
    let observed = h.call("observe", json!({})).await.unwrap();
    println!("after the field became a button: {}", observed["elements"]);
    assert!(
        !h.saw_the_card(),
        "the number reached the agent as the button's name"
    );
    h.call("close", json!({})).await.ok();
}

async fn a_redrawn_number_field_does_not_show_its_value(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    h.call(
        "open",
        json!({"url": format!("{local}/card-rerender.html")}),
    )
    .await
    .unwrap();
    let args = h.paying(&card, "Pay $10.00").await;
    h.pay(args).await.unwrap();
    let observed = h.call("observe", json!({})).await.unwrap();
    println!("after the shop redrew its form: {}", observed["elements"]);
    let number = &observed["elements"][0];
    assert_eq!(
        (number["name"].as_str(), &number["secret"], &number["value"]),
        (Some("Card number"), &json!(true), &Value::Null)
    );
    assert!(
        !h.saw_the_card(),
        "the redrawn field's value reached the agent"
    );
    h.call("close", json!({})).await.ok();
}

async fn a_card_saved_with_spaces_fills_by_its_digits(engine: &str) {
    let (mut h, _, local, _, _keep) = shop(engine).await;
    // As an older latch kept it, into a number field of 16 characters.
    let old = add_as_stored(&h, "Old card", " 4242 4242 4242 4242");
    h.call(
        "open",
        json!({"url": format!("{local}/checkout.html?max16")}),
    )
    .await
    .unwrap();
    let args = h.paying(&old, "Pay").await;
    h.pay(args).await.unwrap();
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

async fn a_card_with_no_expiry_fills_nothing_and_says_what_it_lacks(engine: &str) {
    let (mut h, _, local, _, _keep) = shop(engine).await;
    let half = h
        .browsers
        .vault
        .with(|s| {
            s.add(item(
                CARD,
                "Half card",
                &[],
                &[("number", NUMBER), ("code", CVV)],
            ))
        })
        .unwrap()
        .item;
    h.call("open", json!({"url": format!("{local}/checkout.html")}))
        .await
        .unwrap();
    let page = h.call("observe", json!({})).await.unwrap();
    let number = find(&page, "textbox", "Card number");
    let cvv = find(&page, "textbox", "CVV");
    let args = json!({"item": half, "fields": [["number", [&number]], ["code", [&cvv]]]});
    let (filled, _) = h.gated_fill(args).await;
    let failure = filled.unwrap_err();
    assert_eq!(failure.code, "card_incomplete");
    assert_eq!(
        failure.details["missing"],
        json!(["expiry month", "expiry year"])
    );
    assert!(failure.message.contains("nothing was filled"));
    // In a plan, too, nothing reached the page.
    let step = format!("fill --item {half} --field number={number} --field code={cvv}");
    let stopped = h
        .call(
            "do",
            json!({"request": "r-half",
                   "plan": {"steps": [crate::browser::plan::short_step(&step).unwrap()]}}),
        )
        .await
        .unwrap_err();
    assert_eq!(stopped.code, "card_incomplete");
    assert_eq!(
        stopped.details["trail"][0]["result"], "refused",
        "{}",
        stopped.details
    );
    let after = h.call("observe", json!({})).await.unwrap();
    assert!(
        after["elements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|element| element["filled"].is_null()),
        "{after}"
    );
    h.call("close", json!({})).await.ok();
}

async fn a_card_with_no_code_fills_only_where_the_page_asks_for_none(engine: &str) {
    let (mut h, _, local, _, _keep) = shop(engine).await;
    let plain = h
        .browsers
        .vault
        .with(|s| {
            s.add(item(
                CARD,
                "No code",
                &[],
                &[
                    ("cardholder name", "Ada Lovelace"),
                    ("number", NUMBER),
                    ("expiry month", "4"),
                    ("expiry year", "2031"),
                ],
            ))
        })
        .unwrap()
        .item;
    for query in ["", "?bare", "?nocode"] {
        let url = format!("{local}/checkout.html{query}");
        h.call("open", json!({"url": url})).await.unwrap();
        let shown = h.call("observe", json!({})).await.unwrap();
        let number = find(&shown, "textbox", "Card number");
        let args = json!({"item": plain, "fields": [["number", [number]]]});
        let (filled, _) = h.gated_fill(args).await;
        if query != "?nocode" {
            let failure = filled.unwrap_err();
            assert_eq!(failure.code, "card_incomplete");
            assert_eq!(failure.details["missing"], json!(["code"]));
        } else {
            assert_eq!(filled.unwrap()["submitted"], false);
        }
    }
    h.call("close", json!({})).await.ok();
}

/// A card as an older latch may have kept it: the number as it was
/// typed, spaces and all.
fn add_as_stored(h: &Harness, title: &str, number: &str) -> String {
    h.browsers
        .vault
        .with(|s| {
            s.add_as_stored(item(
                CARD,
                title,
                &[],
                &[
                    ("cardholder name", "Ada Lovelace"),
                    ("number", number),
                    ("expiry month", "04"),
                    ("expiry year", "2031"),
                    ("code", CVV),
                ],
            ))
        })
        .unwrap()
        .item
}

/// The fields a card fill says went in, in order, each once.
fn filled(paid: &Value) -> Vec<String> {
    let mut fields: Vec<String> = Vec::new();
    for field in paid["fields"].as_array().unwrap() {
        let name = field["field"].as_str().unwrap().to_string();
        if field["outcome"] == "filled" && !fields.contains(&name) {
            fields.push(name);
        }
    }
    fields
}

async fn a_hosted_checkout_takes_a_number_however_it_was_saved(engine: &str) {
    let (mut h, plain, local, _, _keep) = shop(engine).await;
    let spaced = add_as_stored(&h, "Spaced card", " 4242 4242 4242 4242");
    let amex = add_as_stored(&h, "Amex", "3782 8224 6310 005");
    for card in [&spaced, &plain, &amex] {
        h.call("open", json!({"url": format!("{local}/card-hosted.html")}))
            .await
            .unwrap();
        let args = h.paying(card, "Pay $10.00").await;
        let paid = h.pay(args).await.unwrap();
        assert_eq!(
            filled(&paid),
            ["number", "expiry", "code", "cardholder name"],
            "{card}"
        );
        let page = h.text().await;
        println!("{card} on the hosted checkout: {page}");
        assert!(page.contains(PAID), "{card}: {page}");
    }
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    assert!(!h.shown.join("\n").replace(' ', "").contains(AMEX));
    h.call("close", json!({})).await.ok();
}

async fn a_two_digit_year_field_gets_two_digits(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let split = h
        .call(
            "open",
            json!({"url": format!("{local}/card-split.html?year2")}),
        )
        .await
        .unwrap();
    let boxes: Vec<String> = (1..=4)
        .map(|n| find(&split, "textbox", &format!("Card number {n}")))
        .collect();
    let fields = json!([
        ["cardholder name", [find(&split, "textbox", "Name on card")]],
        ["number", boxes],
        ["expiry month", [find(&split, "combobox", "Month")]],
        ["expiry year", [find(&split, "textbox", "Year")]],
        ["cvv", [find(&split, "textbox", "CVC")]],
    ]);
    let press = find(&split, "button", "Pay $10.00");
    let paid = h
        .pay(json!({"item": card, "fields": fields, "press": press}))
        .await
        .unwrap();
    assert_eq!(
        filled(&paid),
        [
            "cardholder name",
            "number",
            "expiry month",
            "expiry year",
            "cvv"
        ]
    );
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");
    h.call("close", json!({})).await.ok();
}

async fn an_amex_number_in_four_boxes_of_four_says_it_does_not_split(engine: &str) {
    let (mut h, _, local, _, _keep) = shop(engine).await;
    let amex = add_as_stored(&h, "Amex", AMEX);
    let split = h
        .call("open", json!({"url": format!("{local}/card-split.html")}))
        .await
        .unwrap();
    let boxes: Vec<String> = (1..=4)
        .map(|n| find(&split, "textbox", &format!("Card number {n}")))
        .collect();
    let press = find(&split, "button", "Pay $10.00");
    let refused = h
        .pay(json!({"item": amex, "fields": [["number", boxes]], "press": press}))
        .await
        .unwrap_err();
    println!(
        "an Amex in four boxes: {} ({})",
        refused.code, refused.message
    );
    assert!(
        refused.message.contains(
            "the number (15 characters) does not split into those 4 boxes; nothing was filled"
        ),
        "{}",
        refused.message
    );
    assert!(!h.text().await.contains("payment:"));
    h.call("close", json!({})).await.ok();
}

async fn a_field_that_clears_itself_says_what_happened_and_what_was_filled(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/card-clearing.html")}),
        )
        .await
        .unwrap();
    let fields = json!([
        ["cardholder name", [find(&page, "textbox", "Name on card")]],
        ["number", [find(&page, "textbox", "Card number")]],
        ["expiry", [find(&page, "textbox", "Expiry")]],
        ["cvv", [find(&page, "textbox", "CVV")]],
    ]);
    let press = find(&page, "button", "Pay");
    let refused = h
        .pay(json!({"item": card, "fields": fields, "press": press}))
        .await
        .unwrap_err();
    println!(
        "a field that clears itself: {} ({})",
        refused.code, refused.message
    );
    assert!(
        refused.message.contains(
            "the page did not keep the number latch typed: it cleared it. This stage was not submitted; filled before it, and cleared again: cardholder name; not filled: expiry, cvv. tell the owner what the page did; latch can't fill it there"
        ),
        "{}",
        refused.message
    );
    assert!(!h.text().await.contains("payment:"));
    h.call("close", json!({})).await.ok();
}

impl Harness {
    /// A screenshot of the page now, as the agent gets it.
    pub(super) async fn shot(&mut self) -> Result<Vec<u8>, Failure> {
        let mut audit = serde_json::Map::new();
        let (_, png) = super::super::host_call(
            &self.browsers,
            super::super::CALLER.into(),
            "screenshot",
            &self.id,
            &json!({}),
            None,
            &mut audit,
        )
        .await?;
        Ok(png.expect("a picture"))
    }
}

/// How many of `png`'s pixels are pure red (the fixture's card text) and
/// pure blue (its ZIP).
pub(super) fn reds_and_blues(png: &[u8]) -> (usize, usize) {
    let pixels = pixels(png);
    let red = pixels
        .iter()
        .filter(|[r, g, b]| *r > 200 && *g < 60 && *b < 60)
        .count();
    let blue = pixels
        .iter()
        .filter(|[r, g, b]| *b > 200 && *r < 60 && *g < 60)
        .count();
    (red, blue)
}

/// The pixels of `png`, an 8-bit RGB or RGBA picture as the engines take
/// them, as RGB.
fn pixels(png: &[u8]) -> Vec<[u8; 3]> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut buffer).unwrap();
    let channels = match frame.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        other => panic!("colour type {other:?}"),
    };
    buffer[..frame.buffer_size()]
        .chunks(channels)
        .map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// While the card is in a checkout's fields (the shop's, and a provider's
/// frames), a picture shows exactly those fields blank, a plan's own
/// pictures too, and no script runs; the agent's own Pay then pays.
async fn a_card_in_its_fields_shows_blank_in_pictures_until_pay(engine: &str) {
    let (mut h, card, local, processor, _keep) = shop(engine).await;
    h.call(
        "open",
        json!({"url": format!("{local}/card-elements.html?frame={processor}&colors")}),
    )
    .await
    .unwrap();
    // What the agent types itself shows: the name, red as the card's
    // fields are.
    let page = h.call("observe", json!({})).await.unwrap();
    let step = format!("type {} \"Ada\"", find(&page, "textbox", "Name on card"));
    h.call(
        "do",
        json!({"request": "r-name", "plan": {"steps": [crate::browser::plan::short_step(&step).unwrap()]}}),
    )
    .await
    .unwrap();
    let (red, _) = reds_and_blues(&h.shot().await.unwrap());
    assert!(red > 50, "the agent's own text shows red: {red} pixels");

    let mut args = h.paying(&card, "Pay $10.00").await;
    let press = args["press"].as_str().unwrap().to_string();
    args.as_object_mut().unwrap().remove("press");
    let (filled, _) = h.gated_fill(args).await;
    let filled = filled.unwrap();
    println!("filled: {filled}");
    assert_eq!(filled["submitted"], false);
    let next = filled["next"].as_str().unwrap();
    assert!(
        next.contains("screenshots show them blank")
            && next.contains("press its own button")
            && next.contains("They go when the page does"),
        "{next}"
    );
    let refused = h.call("eval", json!({"script": "1"})).await.unwrap_err();
    assert_eq!(refused.code, "secret_on_page");

    // The agent's ZIP, typed in a plan: its picture shows the ZIP and
    // none of the card.
    let page = h.call("observe", json!({})).await.unwrap();
    let step = format!("type {} \"94110\"", find(&page, "textbox", "ZIP"));
    let typed = h
        .call(
            "do",
            json!({"request": "r-zip", "plan": {"steps": [crate::browser::plan::short_step(&step).unwrap()]}}),
        )
        .await
        .unwrap();
    let shot = typed["trail"][0]["screenshot"]["shot"].to_string();
    let png = crate::browser::steps::shot(&h.browsers, &h.id, super::super::CALLER, "r-zip", &shot)
        .unwrap();
    let (red, blue) = reds_and_blues(&png);
    assert_eq!(red, 0, "a plan's picture shows the card's fields");
    assert!(blue > 50, "a plan's picture lost the ZIP: {blue} pixels");
    let (red, blue) = reds_and_blues(&h.shot().await.unwrap());
    assert_eq!(red, 0, "a screenshot shows the card's fields");
    assert!(blue > 50, "a screenshot lost the ZIP: {blue} pixels");

    h.click(&press).await.unwrap();
    h.call("wait", json!({"text": "payment:", "within": 5}))
        .await
        .unwrap();
    let page = h.text().await;
    assert!(page.contains(PAID), "{page}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

/// A card left in a checkout's fields, Pay never pressed, stays there, out
/// of sight, for as long as its page does; when the page goes, so does the
/// guard, so the next page's own requests go on.
async fn a_card_stays_in_its_fields_until_its_page_goes(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let page = h
        .call("open", json!({"url": format!("{local}/card-hosted.html")}))
        .await
        .unwrap();
    let field = |name: &str| json!([find(&page, "textbox", name)]);
    let (filled, _) = h
        .gated_fill(json!({"item": card, "fields": [
            ["number", field("Card number")], ["code", field("CVC")],
            ["cardholder name", field("Name on card")]]}))
        .await;
    let next = filled.unwrap()["next"].as_str().unwrap().to_string();
    assert!(next.contains("They go when the page does"), "{next}");
    // A later fill of no secret (the expiry) says nothing more.
    let (expiry, _) = h
        .gated_fill(json!({"item": card, "fields": [["expiry", field("Expiry")]]}))
        .await;
    assert!(expiry.unwrap()["next"].is_null());
    // A picture blanks the fields for a moment, and puts their look back.
    h.shot().await.unwrap();
    let refused = h.call("eval", json!({"script": "1"})).await.unwrap_err();
    assert_eq!(refused.code, "secret_on_page");

    // The next page sends a GET holding the card's first digit, which the
    // guard stops while a card may be on a page.
    let digit = &NUMBER[..1];
    h.call(
        "open",
        json!({"url": format!("{local}/checkout-marks.html?probe=x{digit}")}),
    )
    .await
    .unwrap();
    h.call("wait", json!({"text": "probe:", "within": 5}))
        .await
        .unwrap();
    let text = h.text().await;
    assert!(text.contains("probe: ok"), "{text}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

/// Back on a checkout the card was left on, nothing shows the card.
async fn a_card_does_not_come_back_with_the_back_button(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let page = h
        .call("open", json!({"url": format!("{local}/card-hosted.html")}))
        .await
        .unwrap();
    let field = |name: &str| json!([find(&page, "textbox", name)]);
    h.gated_fill(json!({"item": card, "fields": [
        ["number", field("Card number")], ["code", field("CVC")],
        ["cardholder name", field("Name on card")]]}))
        .await
        .0
        .unwrap();
    h.call("open", json!({"url": format!("{local}/next.html")}))
        .await
        .unwrap();
    h.call(
        "do",
        json!({"request": "r-back", "plan": {"steps": [{"literal": {"op": "back"}}]}}),
    )
    .await
    .unwrap();
    let seen = h.call("observe", json!({})).await.unwrap();
    println!("back on the checkout: {}", seen["elements"]);
    // The page came back empty, so nothing is held and eval reads it.
    let script = json!({"script": "[...document.querySelectorAll('input:not([type=hidden])')].map(i => i.value)"});
    let left = h.call("eval", script).await.unwrap();
    let digits = left["value"].to_string().replace([' ', '-'], "");
    assert!(!digits.contains(NUMBER) && !digits.contains(CVV), "{left}");
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

/// A page that takes latch's blanking off a filled field while the picture
/// is taken would show the card in it: the picture is dropped.
async fn a_page_that_takes_the_blanking_off_gets_no_picture(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    h.call(
        "open",
        json!({"url": format!("{local}/card-hosted.html?unblank")}),
    )
    .await
    .unwrap();
    let mut args = h.paying(&card, "Pay $10.00").await;
    args.as_object_mut().unwrap().remove("press");
    h.gated_fill(args).await.0.unwrap();
    let refused = h.shot().await.unwrap_err();
    println!("unblanked: {} ({})", refused.code, refused.message);
    assert_eq!(refused.code, "secret_on_page");
    h.call("close", json!({})).await.ok();
}

/// Leaving a page with a card in its fields empties them with no event a
/// page's script could act on: the count the page kept as it left is the
/// count it ends with.
async fn leaving_a_page_sends_it_no_event(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    h.call("open", json!({"url": format!("{local}/card-hosted.html")}))
        .await
        .unwrap();
    let mut args = h.paying(&card, "Pay $10.00").await;
    args.as_object_mut().unwrap().remove("press");
    h.gated_fill(args).await.0.unwrap();
    h.call("open", json!({"url": format!("{local}/next.html")}))
        .await
        .unwrap();
    let counts = json!({"script": "[localStorage.changes, localStorage.atLeaving]"});
    let counts = h.call("eval", counts).await.unwrap();
    let [changes, at_leaving] = [&counts["value"][0], &counts["value"][1]];
    assert_ne!(changes, "0", "the fill made no events: {counts}");
    assert_eq!(changes, at_leaving, "{counts}");
    h.call("close", json!({})).await.ok();
}

/// A press whose form goes out late, or whose answer comes late, sends the
/// whole card: the fields stay until the next page has replaced this one.
async fn a_slow_or_late_submit_still_sends_the_whole_card(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    for shape in ["slow", "late"] {
        h.call(
            "open",
            json!({"url": format!("{local}/card-hosted.html?{shape}")}),
        )
        .await
        .unwrap();
        let mut args = h.paying(&card, "Pay $10.00").await;
        let press = args["press"].as_str().unwrap().to_string();
        args.as_object_mut().unwrap().remove("press");
        h.gated_fill(args).await.0.unwrap();
        h.click(&press).await.unwrap();
        // Pressed, the form not yet sent: the page and its fields stand.
        if shape == "late" {
            let seen = h.call("observe", json!({})).await.unwrap();
            let held = seen["elements"].as_array().unwrap();
            assert!(held.iter().any(|e| e["filled"] == true), "{seen}");
        }
        h.call("wait", json!({"text": "payment:", "within": 8}))
            .await
            .unwrap();
        let page = h.text().await;
        assert!(page.contains(PAID), "{shape}: {page}");
    }
    assert!(!h.saw_the_card(), "the card reached a result or the audit");
    h.call("close", json!({})).await.ok();
}

async fn stress_reads_a_tab_as_it_commits(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let mut hit = Vec::new();
    for (shape, filled) in [
        ("late", true), ("late", false), ("late", true), ("late", false),
        ("late", true), ("late", false), ("late", true), ("late", false),
    ] {
        h.call("open", json!({"url": format!("{local}/card-hosted.html?{shape}")})).await.unwrap();
        let mut args = h.paying(&card, "Pay $10.00").await;
        let press = args["press"].as_str().unwrap().to_string();
        args.as_object_mut().unwrap().remove("press");
        if filled {
            h.gated_fill(args).await.0.unwrap();
        }
        h.click(&press).await.unwrap();
        let began = std::time::Instant::now();
        let mut reads = 0;
        while began.elapsed().as_secs() < 5 {
            reads += 1;
            match h.call("wait", json!({"text": "payment:", "within": 0.001})).await {
                Ok(_) => break,
                Err(failure) if failure.code == "timeout" => {}
                Err(failure) => {
                    hit.push(format!("{shape} filled={filled} after {:?}: {} {}", began.elapsed(), failure.code, failure.message));
                    break;
                }
            }
        }
        println!("{shape} filled={filled}: {reads} reads in {:?}", began.elapsed());
    }
    h.call("close", json!({})).await.ok();
    assert!(hit.is_empty(), "{hit:#?}");
}

/// One click through a plan, as the agent presses a button: its trail step.
async fn pressed(h: &mut Harness, target: &str) -> Value {
    h.click(target).await.unwrap()["trail"][0].clone()
}

/// A press the page refuses says so by what the page marks, however it marks
/// it, and that nothing changed; a press that goes through says neither, and
/// a page that marks nothing is not called complete.
async fn a_click_says_what_the_page_marks_and_when_it_changed_nothing(engine: &str) {
    let (mut h, card, local, _, _keep) = shop(engine).await;
    let url = format!("{local}/checkout-marks.html");
    let page = h.call("open", json!({"url": url})).await.unwrap();
    let pay = find(&page, "button", "Pay");
    let refused = pressed(&mut h, &pay).await;
    assert!(
        refused["unchanged"]
            .as_str()
            .unwrap()
            .contains("take a screenshot"),
        "{refused}"
    );
    assert_eq!(
        refused["marks"],
        json!({"required_empty": ["Cardholder name", "ZIP"], "invalid": ["ZIP"]}),
        "{refused}"
    );

    // A click that changed only a state the page shows is no "nothing".
    let more = find(&page, "button", "More");
    let opened = pressed(&mut h, &more).await;
    assert!(opened["unchanged"].is_null(), "{opened}");

    let page = h
        .call("open", json!({"url": format!("{url}?alert")}))
        .await
        .unwrap();
    let said = pressed(&mut h, &find(&page, "button", "Pay")).await;
    assert_eq!(
        said["marks"]["errors"],
        json!(["Your ZIP is incomplete."]),
        "{said}"
    );

    let page = h
        .call("open", json!({"url": format!("{url}?native")}))
        .await
        .unwrap();
    let native = pressed(&mut h, &find(&page, "button", "Pay")).await;
    assert_eq!(
        native["marks"]["required_empty"],
        json!(["Cardholder name", "ZIP"]),
        "{native}"
    );
    assert_eq!(native["marks"]["invalid"], json!(["ZIP"]), "{native}");

    // With both fields given the press goes through, and nothing is marked.
    // The page then disables its fields, one by one or by the fieldset
    // around them: it is working, and a fill waits.
    for (shape, tag) in [("", "fields"), ("?fieldset", "fieldset")] {
        let page = h
            .call("open", json!({"url": format!("{url}{shape}")}))
            .await
            .unwrap();
        for (field, text) in [("Cardholder name", "Ada"), ("ZIP", "94110")] {
            let step = format!("type {} \"{text}\"", find(&page, "textbox", field));
            h.call(
                "do",
                json!({"request": format!("r-{text}-{tag}"), "plan": {"steps": [crate::browser::plan::short_step(&step).unwrap()]}}),
            )
            .await
            .unwrap();
        }
        let paid = pressed(&mut h, &find(&page, "button", "Pay")).await;
        assert!(paid["unchanged"].is_null(), "{shape}: {paid}");
        assert!(paid["marks"].is_null(), "{shape}: {paid}");
        let seen = h.call("observe", json!({})).await.unwrap();
        let working = find(&seen, "button", "Processing");
        assert!(!working.is_empty());
        let name = find(&seen, "textbox", "Cardholder name");
        let (refill, _) = h
            .gated_fill(json!({"item": card, "fields": [["cardholder name", [name]]]}))
            .await;
        let refused = refill.unwrap_err();
        assert_eq!(refused.code, "fill_refused", "{shape}: {}", refused.message);
        assert!(refused.message.contains("disabled"), "{}", refused.message);
    }

    h.call("close", json!({})).await.ok();
}

/// Text a page hides in a button is not its name, whichever way it hides
/// it, and hiding part of it leaves the rest of the word whole.
async fn a_button_is_named_by_the_text_a_person_sees(engine: &str) {
    let (mut h, _, local, _, _keep) = shop(engine).await;
    let page = h
        .call(
            "open",
            json!({"url": format!("{local}/checkout-marks.html")}),
        )
        .await
        .unwrap();
    let names: Vec<&str> = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|element| element["role"] == "button")
        .map(|element| element["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Pay", "Save", "Send", "Place", "More", "Close"],
        "{page}"
    );
    h.call("close", json!({})).await.ok();
}
