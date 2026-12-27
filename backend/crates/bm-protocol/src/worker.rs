//! Task priority and auto-off policy shared between the conductor and the UI.

use serde::{Deserialize, Serialize};

/// Runtime state of a pipeline step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TaskState {
    Active,
    Disabled,
    Unavailable { reason: String },
}

/// One step in a priority chain with its current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPriorityEntry {
    pub step: String,
    pub state: TaskState,
}

/// Ordered list of steps; rank is position, with unlisted steps at the end.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PriorityChain {
    pub entries: Vec<TaskPriorityEntry>,
}

impl PriorityChain {
    /// Builds a chain of Active steps in the given order.
    pub fn from_steps(steps: &[&str]) -> Self {
        Self {
            entries: steps
                .iter()
                .map(|step| TaskPriorityEntry {
                    step: (*step).to_owned(),
                    state: TaskState::Active,
                })
                .collect(),
        }
    }

    /// Position of `step` in the chain, or `usize::MAX` when absent.
    pub fn rank(&self, step: &str) -> usize {
        self.entries
            .iter()
            .position(|entry| entry.step == step)
            .unwrap_or(usize::MAX)
    }

    /// Unlisted steps are allowed; listed steps only when Active.
    pub fn is_allowed(&self, step: &str) -> bool {
        match self.entry(step) {
            None => true,
            Some(entry) => matches!(entry.state, TaskState::Active),
        }
    }

    /// True only when the step is listed and disabled by the user.
    pub fn is_disabled(&self, step: &str) -> bool {
        self.entry(step)
            .is_some_and(|entry| matches!(entry.state, TaskState::Disabled))
    }

    /// Updates the user-disabled flag; unlisting is not implied.
    pub fn set_disabled(&mut self, step: &str, disabled: bool) {
        if let Some(entry) = self.entry_mut(step) {
            if disabled {
                entry.state = TaskState::Disabled;
            } else if matches!(entry.state, TaskState::Disabled) {
                entry.state = TaskState::Active;
            }
        } else if disabled {
            self.entries.push(TaskPriorityEntry {
                step: step.to_owned(),
                state: TaskState::Disabled,
            });
        }
    }

    /// Toggles Active / Unavailable while preserving a user Disabled state.
    pub fn set_availability(&mut self, step: &str, unavailable_reason: Option<String>) {
        if let Some(entry) = self.entry_mut(step) {
            if matches!(entry.state, TaskState::Disabled) {
                return;
            }
            entry.state = match unavailable_reason {
                Some(reason) => TaskState::Unavailable { reason },
                None => TaskState::Active,
            };
        } else if let Some(reason) = unavailable_reason {
            self.entries.push(TaskPriorityEntry {
                step: step.to_owned(),
                state: TaskState::Unavailable { reason },
            });
        }
    }

    /// Moves listed steps to the front in order; the rest keep relative order.
    pub fn reorder(&mut self, ordered_steps: &[String]) {
        let mut remaining = std::mem::take(&mut self.entries);
        let mut reordered = Vec::with_capacity(remaining.len());
        for step in ordered_steps {
            if let Some(pos) = remaining.iter().position(|entry| &entry.step == step) {
                reordered.push(remaining.remove(pos));
            }
        }
        reordered.append(&mut remaining);
        self.entries = reordered;
    }

    fn entry(&self, step: &str) -> Option<&TaskPriorityEntry> {
        self.entries.iter().find(|entry| entry.step == step)
    }

    fn entry_mut(&mut self, step: &str) -> Option<&mut TaskPriorityEntry> {
        self.entries.iter_mut().find(|entry| entry.step == step)
    }
}

/// What the conductor does once work drains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoOffMode {
    Exit,
    Standby,
    #[default]
    Never,
}

/// Auto-off behavior and grace period before shutting down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoOffPolicy {
    #[serde(default)]
    pub mode: AutoOffMode,
    #[serde(default = "default_grace_secs")]
    pub grace_secs: u64,
}

const fn default_grace_secs() -> u64 {
    600
}

impl Default for AutoOffPolicy {
    fn default() -> Self {
        Self {
            mode: AutoOffMode::Never,
            grace_secs: default_grace_secs(),
        }
    }
}

#[cfg(test)]
mod tests;
