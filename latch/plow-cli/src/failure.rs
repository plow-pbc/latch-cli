//! How a command fails: one JSON line on stderr,
//! `{"error": {"code", "message", "next", "exit"}}`, and the exit it names.
//! An agent branches on `code`; `plow help --json` lists every code.

use std::process::ExitCode;

/// Each process exit and what the agent should do after it.
pub const EXITS: &[(u8, &str)] = &[
    (2, "The command line is wrong; fix the command."),
    (4, "Refused; don't retry."),
];

/// An error code and the exit it always comes with.
#[derive(Clone, Copy, Debug)]
pub struct Code {
    pub name: &'static str,
    pub exit: u8,
}

pub const USAGE: Code = Code {
    name: "usage",
    exit: 2,
};

pub const BAD_SIGNATURE: Code = Code {
    name: "bad_signature",
    exit: 4,
};

/// Every code plow reports.
pub const CODES: &[Code] = &[USAGE, BAD_SIGNATURE];

#[derive(Debug)]
pub struct Failure {
    code: Code,
    message: String,
    next: Option<String>,
}

impl Failure {
    pub fn new(code: Code, message: String) -> Failure {
        Failure {
            code,
            message,
            next: None,
        }
    }

    /// The one command that fixes it.
    pub fn next(mut self, command: &str) -> Failure {
        self.next = Some(command.to_string());
        self
    }

    pub fn to_json(&self) -> String {
        let mut error = serde_json::json!({ "code": self.code.name, "message": self.message });
        if let Some(next) = &self.next {
            error["next"] = next.as_str().into();
        }
        error["exit"] = self.code.exit.into();
        serde_json::json!({ "error": error }).to_string()
    }

    /// Puts the error line on stderr and gives the exit it names.
    pub fn report(self) -> ExitCode {
        eprintln!("{}", self.to_json());
        ExitCode::from(self.code.exit)
    }
}
