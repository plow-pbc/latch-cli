//! What a command writes to stdout. A reader that stopped reading
//! (`plow help | head`) is no error: the command did its work.

use std::io::Write;

use serde::Serialize;

/// One JSON object on one line, or indented with `--pretty`: the same
/// content either way.
pub fn print_json(value: &impl Serialize, pretty: bool) {
    let text = match pretty {
        true => serde_json::to_string_pretty(value),
        false => serde_json::to_string(value),
    };
    print_text(&format!("{}\n", text.expect("output serializes")));
}

pub fn print_text(text: &str) {
    let mut out = std::io::stdout().lock();
    if let Err(err) = out.write_all(text.as_bytes()).and_then(|()| out.flush())
        && err.kind() != std::io::ErrorKind::BrokenPipe
    {
        panic!("failed printing to stdout: {err}");
    }
}
