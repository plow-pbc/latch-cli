//! How a command fails: one JSON line on stderr,
//! `{"error": {"code", "message", "next", "exit"}}`, and the exit it names.
//! An agent branches on `code`; `plow help --json` lists every code.

use std::process::ExitCode;

/// Each process exit and what the agent should do after it.
pub const EXITS: &[(u8, &str)] = &[
    (1, "It failed; the error says why and what fixes it."),
    (2, "The command line is wrong; fix the command."),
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

/// Something plow does itself failed, such as writing a file, or a
/// `claude` command it ran.
pub const FAILED: Code = Code {
    name: "failed",
    exit: 1,
};
/// Claude Code's `claude` command can't be run.
pub const CLAUDE_NOT_FOUND: Code = Code {
    name: "claude_not_found",
    exit: 1,
};
/// A debug build, which every Claude Code session would start, won't install.
pub const DEBUG_BUILD: Code = Code {
    name: "debug_build",
    exit: 2,
};
/// plow's plugin isn't running in the session, or speaks another version.
pub const NEEDS_SETUP: Code = Code {
    name: "needs_setup",
    exit: 1,
};
/// Another live Claude Code session receives the agent's chats.
pub const RECEIVING_ELSEWHERE: Code = Code {
    name: "receiving_elsewhere",
    exit: 1,
};
/// `PLOW_RECEIVE=off`: this plow hands no session the agent's chats.
pub const RECEIVING_OFF: Code = Code {
    name: "receiving_off",
    exit: 1,
};
/// Nothing says where to reach Plow chat.
pub const NOT_CONFIGURED: Code = Code {
    name: "not_configured",
    exit: 2,
};

/// Every code plow reports.
pub const CODES: &[Code] = &[
    USAGE,
    FAILED,
    CLAUDE_NOT_FOUND,
    DEBUG_BUILD,
    NEEDS_SETUP,
    RECEIVING_ELSEWHERE,
    RECEIVING_OFF,
    NOT_CONFIGURED,
];

#[derive(Debug)]
pub struct Failure {
    pub code: Code,
    message: String,
    next: Option<String>,
    /// More about it, as fields of the error beside `code`.
    pub details: serde_json::Map<String, serde_json::Value>,
}

impl Failure {
    pub fn new(code: Code, message: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
            next: None,
            details: serde_json::Map::new(),
        }
    }

    /// The one command that fixes it.
    pub fn next(mut self, command: &str) -> Failure {
        self.next = Some(command.to_string());
        self
    }

    pub fn detail(mut self, key: &str, value: impl Into<serde_json::Value>) -> Failure {
        self.details.insert(key.to_string(), value.into());
        self
    }

    pub fn to_json(&self) -> String {
        let mut error = serde_json::Value::Object(self.details.clone());
        error["code"] = self.code.name.into();
        error["message"] = self.message.as_str().into();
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
