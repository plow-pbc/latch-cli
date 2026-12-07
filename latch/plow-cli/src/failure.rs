//! How a command fails: one JSON line on stderr,
//! `{"error": {"code", "message", "next", "exit"}}`, and the exit it names.
//! An agent branches on `code`; `plow help --json` lists every code.

use std::process::ExitCode;

/// The process exit, by what the agent should do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Usage,
}

impl Exit {
    pub const ALL: [Exit; 1] = [Exit::Usage];

    /// What the agent should do, as `plow help --json` tells it.
    pub fn meaning(self) -> &'static str {
        match self {
            Exit::Usage => "The command line is wrong; fix the command.",
        }
    }
}

impl From<Exit> for u8 {
    fn from(exit: Exit) -> u8 {
        match exit {
            Exit::Usage => 2,
        }
    }
}

/// An error code and the exit it always comes with.
#[derive(Clone, Copy, Debug)]
pub struct Code {
    pub name: &'static str,
    pub exit: Exit,
}

pub mod code {
    use super::{Code, Exit};

    #[allow(non_upper_case_globals)]
    pub const usage: Code = Code {
        name: "usage",
        exit: Exit::Usage,
    };
}

/// Every code plow reports.
pub const CODES: &[Code] = &[code::usage];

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
        error["exit"] = u8::from(self.code.exit).into();
        serde_json::json!({ "error": error }).to_string()
    }

    /// Puts the error line on stderr and gives the exit it names.
    pub fn report(self) -> ExitCode {
        eprintln!("{}", self.to_json());
        ExitCode::from(u8::from(self.code.exit))
    }
}
