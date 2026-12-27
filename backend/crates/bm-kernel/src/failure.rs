//! What can go wrong in a step, and the verdict a gate returns (spec §8).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::steps::{Scope, StepId};

/// The kinds of failure. The kind fixes the route, and whether it spends an ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Transport,
    Rate,
    Timeout,
    Context,
    Content,
    Contract,
    Capability,
    Resource,
    Config,
    Permanent,
}

impl fmt::Display for FailureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FailureKind::Transport => "transport",
            FailureKind::Rate => "rate",
            FailureKind::Timeout => "timeout",
            FailureKind::Context => "context",
            FailureKind::Content => "content",
            FailureKind::Contract => "contract",
            FailureKind::Capability => "capability",
            FailureKind::Resource => "resource",
            FailureKind::Config => "config",
            FailureKind::Permanent => "permanent",
        })
    }
}

/// Everything that can go wrong, in one struct.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub kind: FailureKind,
    pub code: String,
    pub why: String,
    pub blame: StepId,
    pub attempt: u32,
    /// Seconds, where a route waits before it tries again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

impl Failure {
    pub fn new(
        kind: FailureKind,
        code: impl Into<String>,
        why: impl Into<String>,
        blame: StepId,
        attempt: u32,
    ) -> Failure {
        Failure {
            kind,
            code: code.into(),
            why: why.into(),
            blame,
            attempt,
            retry_after: None,
        }
    }

    /// Whether getting past it costs one of the step's asks (spec §8).
    pub fn spends_an_ask(&self) -> bool {
        matches!(self.kind, FailureKind::Content | FailureKind::Contract)
    }

    /// Whether everything stops until someone fixes a file or a setting.
    pub fn stops_the_run(&self) -> bool {
        self.kind == FailureKind::Config
    }

    /// Whether the job comes back to be tried again (the network, the site's
    /// rate limit, a timeout), and so is recorded only once its tries are
    /// spent (spec §8).
    pub fn comes_back(&self) -> bool {
        matches!(
            self.kind,
            FailureKind::Transport
                | FailureKind::Rate
                | FailureKind::Timeout
                | FailureKind::Capability
                | FailureKind::Resource
        )
    }
}

impl std::error::Error for Failure {}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} failure at {} (attempt {}): {}: {}",
            self.kind, self.blame, self.attempt, self.code, self.why
        )
    }
}

/// What a gate decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Next,
    Retry,
    #[serde(alias = "jump")]
    Back,
    Exit,
}

/// One gate's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
}

impl Verdict {
    pub fn next() -> Verdict {
        Verdict {
            action: Action::Next,
            code: None,
            feedback: None,
            why: None,
            to: None,
            scope: None,
        }
    }

    /// Reads a verdict table. A table that is not one is an error.
    pub fn parse(table: &Value) -> Result<Verdict, String> {
        let Some(action) = table.get("action").and_then(Value::as_str) else {
            return Err("a gate returns a table with an action".to_owned());
        };
        let action = match action {
            "next" => Action::Next,
            "retry" => Action::Retry,
            "back" => Action::Back,
            "exit" => Action::Exit,
            other => {
                return Err(format!(
                    "a verdict's action is next, retry, back or exit, not {other:?}"
                ))
            }
        };
        let text = |field: &str| match table.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("a verdict's `{field}` is text")),
        };
        let to = match table.get("to") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) => Some(
                name.parse::<StepId>()
                    .map_err(|_| format!("a verdict jumps to a step, and {name:?} is not one"))?,
            ),
            Some(_) => return Err("a verdict's `to` is a step name".to_owned()),
        };
        let scope = match table.get("scope") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => match s.as_str() {
                "part" => Some(Scope::Part),
                "chapter" => Some(Scope::Chapter),
                other => return Err(format!("a jump's scope is part or chapter, not {other:?}")),
            },
            Some(_) => return Err("a verdict's `scope` is part or chapter".to_owned()),
        };
        let verdict = Verdict {
            action,
            code: text("code")?,
            feedback: text("feedback")?,
            why: text("why")?,
            to,
            scope,
        };
        let missing = match (verdict.action, &verdict.code) {
            (Action::Retry | Action::Exit, None) => Some("code"),
            _ => None,
        };
        match missing {
            None => Ok(verdict),
            Some(field) => Err(format!(
                "a {} verdict names its `{field}`",
                verdict.action.name()
            )),
        }
    }

    /// Whether this verdict outranks `other`: `back`, then `retry`, then `next`.
    pub fn outranks(&self, other: &Verdict) -> bool {
        severity(self.action) > severity(other.action)
    }
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Next => "next",
            Action::Retry => "retry",
            Action::Back => "back",
            Action::Exit => "exit",
        }
    }
}

fn severity(action: Action) -> u8 {
    match action {
        Action::Next => 0,
        Action::Retry => 1,
        Action::Back | Action::Exit => 2,
    }
}

#[cfg(test)]
mod tests;
