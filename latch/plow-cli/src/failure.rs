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

/// Something plow does itself failed, such as writing a file.
pub const FAILED: Code = Code {
    name: "failed",
    exit: 1,
};
/// Claude Code's `claude` command can't be run.
pub const CLAUDE_NOT_FOUND: Code = Code {
    name: "claude_not_found",
    exit: 1,
};
/// A `claude` command plow ran failed.
pub const CLAUDE_FAILED: Code = Code {
    name: "claude_failed",
    exit: 1,
};
/// A debug build, which every Claude Code session would start, won't install.
pub const DEBUG_BUILD: Code = Code {
    name: "debug_build",
    exit: 2,
};
/// plow was run by another name, which Claude Code would start it by.
pub const NO_PLOW_NAME: Code = Code {
    name: "no_plow_name",
    exit: 1,
};
/// `plow mcp claude` run by hand.
pub const STDIN_IS_TERMINAL: Code = Code {
    name: "stdin_is_terminal",
    exit: 2,
};
/// A session joined a chat without plow's plugin running in it.
pub const NEEDS_SETUP: Code = Code {
    name: "needs_setup",
    exit: 1,
};
/// A call of the plugin's internal tool that the plugin didn't make.
pub const PLUGIN_ONLY: Code = Code {
    name: "plugin_only",
    exit: 2,
};
/// The plugin and its server speak different versions of their exchange.
pub const PROTOCOL_MISMATCH: Code = Code {
    name: "protocol_mismatch",
    exit: 1,
};
/// No chat source to read chats from.
pub const NO_CHAT_SOURCE: Code = Code {
    name: "no_chat_source",
    exit: 1,
};

/// Every code plow reports.
pub const CODES: &[Code] = &[
    USAGE,
    FAILED,
    CLAUDE_NOT_FOUND,
    CLAUDE_FAILED,
    DEBUG_BUILD,
    NO_PLOW_NAME,
    STDIN_IS_TERMINAL,
    NEEDS_SETUP,
    PLUGIN_ONLY,
    PROTOCOL_MISMATCH,
    NO_CHAT_SOURCE,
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
