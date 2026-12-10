//! How a command fails: one JSON line on stderr,
//! `{"error": {"code", "message", "next", "exit", ...details}}`, and the exit
//! it names. An agent branches on `code`; `plow help --json` lists every code.
//! The codes are latch's (`latch/src/failure.rs`), with latch's exits.
//! `plow setup` at a terminal gives a person the message and `next` as text.

use std::process::ExitCode;

use serde_json::{Map, Value};

/// Each process exit and what the agent should do after it.
pub const EXITS: &[(u8, &str)] = &[
    (1, "The operation failed; read the error."),
    (
        2,
        "The command line or this machine's Plow setup is wrong; fix it.",
    ),
    (4, "Plow refused; don't retry."),
    (
        5,
        "The connection was lost after the request was sent; read the chat before resending.",
    ),
];

/// An error code and the exit it always comes with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code {
    pub name: &'static str,
    pub exit: u8,
}

macro_rules! codes {
    ($($name:ident: $exit:literal,)*) => {
        $(pub const $name: Code = Code { name: stringify!($name), exit: $exit };)*
        /// Every code plow reports.
        pub const CODES: &[Code] = &[$($name),*];
    };
}

#[allow(non_upper_case_globals)]
pub mod code {
    use super::Code;
    codes! {
        failed: 1,
        plow_unreachable: 1,
        repeat: 1,
        claude_not_found: 1,
        needs_setup: 1,
        folder_in_use: 1,
        receiving_off: 1,
        usage: 2,
        no_credential: 2,
        not_an_agent: 2,
        no_such_chat: 2,
        no_such_attachment: 2,
        no_such_message: 2,
        not_configured: 2,
        plow_denied: 4,
        bad_signature: 4,
        outcome_unknown: 5,
    }
}

pub use code::{
    CODES, bad_signature as BAD_SIGNATURE, claude_not_found as CLAUDE_NOT_FOUND, failed as FAILED,
    folder_in_use as FOLDER_IN_USE, needs_setup as NEEDS_SETUP, not_configured as NOT_CONFIGURED,
    receiving_off as RECEIVING_OFF, usage as USAGE,
};

#[derive(Clone, Debug)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    next: Option<String>,
    pub details: Map<String, Value>,
}

impl Failure {
    pub fn new(code: Code, message: String) -> Failure {
        Failure {
            code,
            message,
            next: None,
            details: Map::new(),
        }
    }

    /// The one command that fixes it.
    pub fn next(mut self, command: &str) -> Failure {
        self.next = Some(command.to_string());
        self
    }

    /// A field for a program to read, beside the contract's own.
    pub fn detail(mut self, name: &str, value: impl Into<Value>) -> Failure {
        self.details.insert(name.to_string(), value.into());
        self
    }

    /// The error object: the details first, so none can stand in for the
    /// contract's own fields.
    pub fn error(&self) -> Value {
        let mut error = self.details.clone();
        error.insert("code".into(), self.code.name.into());
        error.insert("message".into(), self.message.as_str().into());
        if let Some(next) = &self.next {
            error.insert("next".into(), next.as_str().into());
        }
        error.insert("exit".into(), self.code.exit.into());
        Value::Object(error)
    }

    pub fn to_json(&self) -> String {
        serde_json::json!({ "error": self.error() }).to_string()
    }

    /// For a person: the message, then the command that fixes it.
    pub fn text(&self) -> String {
        match &self.next {
            Some(next) => format!("{}\n\nNext: {next}", self.message),
            None => self.message.clone(),
        }
    }

    /// Puts the error line on stderr and gives the exit it names.
    pub fn report(self) -> ExitCode {
        eprintln!("{}", self.to_json());
        ExitCode::from(self.code.exit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_exits_with_a_listed_exit() {
        for code in CODES {
            assert!(EXITS.iter().any(|&(exit, _)| exit == code.exit), "{code:?}");
        }
    }

    #[test]
    fn a_detail_cannot_replace_the_code() {
        let failure = Failure::new(code::repeat, "held".into())
            .detail("code", "forged")
            .detail("uid", "msg_1");
        let error = failure.error();
        assert_eq!(failure.text(), "held");
        assert_eq!(
            failure.next("plow setup").text(),
            "held\n\nNext: plow setup"
        );
        assert_eq!(error["code"], "repeat");
        assert_eq!(error["uid"], "msg_1");
    }
}
