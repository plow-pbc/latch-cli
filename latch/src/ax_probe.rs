//! `latch ax-probe`: whether Safari takes this app's Accessibility input as
//! a person's. It asks macOS for Accessibility (the prompt puts the app in
//! System Settings' list), then presses the element labelled `BUTTON` in
//! Safari's accessibility tree and types into the one labelled `FIELD`,
//! keys posted to Safari alone. The page under test records what arrived;
//! this only says what it sent. Run it from LaunchServices
//! (`open -n APP --args … ax-probe --pid PID`) so the grant asked for is the
//! app's, not the terminal's.

use std::ffi::c_void;
use std::time::Duration;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::{CFString, CFStringRef};
use serde_json::{Value, json};

const BUTTON: &str = "latch-ax-probe-button";
const FIELD: &str = "latch-ax-probe-field";
/// The most elements searched for one label: a page's tree is a few thousand.
const SEARCH_LIMIT: usize = 20_000;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> i32;
    fn AXUIElementPerformAction(element: CFTypeRef, action: CFStringRef) -> i32;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> CFTypeRef;
    fn CGEventKeyboardSetUnicodeString(event: CFTypeRef, length: usize, text: *const u16);
    fn CGEventPostToPid(pid: i32, event: CFTypeRef);
}

pub fn run(pid: i32) -> Value {
    if !trusted() {
        return json!({"trusted": false});
    }
    // SAFETY: a new reference, owned by the wrapper.
    let app = unsafe { CFType::wrap_under_create_rule(AXUIElementCreateApplication(pid)) };
    let press = find(&app, BUTTON).map(|button| {
        // SAFETY: `button` is a live AXUIElement.
        unsafe {
            AXUIElementPerformAction(
                button.as_CFTypeRef(),
                CFString::from_static_string("AXPress").as_concrete_TypeRef(),
            )
        }
    });
    let focus = find(&app, FIELD).map(|field| {
        // SAFETY: `field` is a live AXUIElement.
        let err = unsafe {
            AXUIElementSetAttributeValue(
                field.as_CFTypeRef(),
                CFString::from_static_string("AXFocused").as_concrete_TypeRef(),
                CFBoolean::true_value().as_CFTypeRef(),
            )
        };
        if err == 0 {
            type_text(pid, "ok");
        }
        err
    });
    // Each is the AXError of the action, 0 for success; null if the label was not found.
    json!({"trusted": true, "press": press, "focus": focus})
}

fn trusted() -> bool {
    // SAFETY: a constant the framework defines.
    let key = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(key, CFBoolean::true_value())]);
    // SAFETY: a valid dictionary.
    unsafe { AXIsProcessTrustedWithOptions(options.as_CFTypeRef()) != 0 }
}

fn attribute(element: &CFType, name: &'static str) -> Option<CFType> {
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: on success `value` is a new reference, owned by the wrapper.
    unsafe {
        let err = AXUIElementCopyAttributeValue(
            element.as_CFTypeRef(),
            CFString::from_static_string(name).as_concrete_TypeRef(),
            &mut value,
        );
        (err == 0 && !value.is_null()).then(|| CFType::wrap_under_create_rule(value))
    }
}

/// The first element, depth first, whose description or title is `label`.
fn find(root: &CFType, label: &str) -> Option<CFType> {
    let mut stack = vec![root.clone()];
    let mut searched = 0;
    while let Some(element) = stack.pop() {
        searched += 1;
        if searched > SEARCH_LIMIT {
            return None;
        }
        let named = ["AXDescription", "AXTitle"].iter().any(|name| {
            attribute(&element, name)
                .and_then(|value| value.downcast::<CFString>())
                .is_some_and(|text| text == label)
        });
        if named {
            return Some(element);
        }
        if let Some(children) =
            attribute(&element, "AXChildren").and_then(|value| value.downcast::<CFArray>())
        {
            // SAFETY: each item is an AXUIElement the array keeps alive.
            stack.extend(
                children
                    .iter()
                    .map(|child| unsafe { CFType::wrap_under_get_rule(*child) }),
            );
        }
    }
    None
}

/// `text` as key presses posted to `pid` alone, at a person's pace.
fn type_text(pid: i32, text: &str) {
    for unit in text.encode_utf16() {
        for down in [true, false] {
            // SAFETY: a new event, owned by the wrapper; the string is one UTF-16 unit.
            unsafe {
                let event = CFType::wrap_under_create_rule(CGEventCreateKeyboardEvent(
                    std::ptr::null(),
                    0,
                    down,
                ));
                CGEventKeyboardSetUnicodeString(event.as_CFTypeRef(), 1, &unit);
                CGEventPostToPid(pid, event.as_CFTypeRef());
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}
