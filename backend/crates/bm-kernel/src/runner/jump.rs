//! Following a jump: rejecting the target's live artifacts and recording the
//! jump with its feedback (spec §8).

use super::*;
use anyhow::Context;

use crate::ledger::at_or_after;

impl Runner<'_> {
    /// Steps back to the immediately preceding step, rejecting its live
    /// artifacts (and anything after it in scope) and recording the feedback.
    pub(super) fn resolve_back(
        &mut self,
        frame: &Frame<'_>,
        feedback: Option<String>,
    ) -> Result<Outcome> {
        let to = crate::steps::prev(frame.step)
            .with_context(|| format!("{} has no previous step to go back to", frame.step))?;
        let scope = if decl(to).part_job && matches!(frame.unit, Unit::Part { .. }) {
            Scope::Part
        } else {
            Scope::Chapter
        };
        let target = match scope {
            Scope::Part => *frame.unit,
            Scope::Chapter => Unit::Chapter {
                id: frame
                    .unit
                    .chapter()
                    .context("a chapter back starts on a chapter or part")?,
            },
        };
        let feedback = feedback.unwrap_or_default();
        self.reject_target(&target, to)?;
        self.ws.ledger_mut().append(LogKind::Jump {
            unit: target,
            from: frame.step,
            to,
            feedback: feedback.clone(),
        })?;
        crate::bible::rebuild(self.ws)?;
        Ok(Outcome::Jump {
            to,
            scope,
            feedback,
        })
    }

    /// Rejects the live artifacts the jump's target covers from its step on.
    fn reject_target(&mut self, target: &Unit, to: StepId) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        let mut rejected = Vec::new();
        for (at, event) in self.ws.ledger().events().iter().enumerate().rev() {
            let LogKind::Artifact { record } = &event.kind else {
                continue;
            };
            if record.status != Status::Accepted {
                continue;
            }
            let Some(step) = record.step else {
                continue;
            };
            if !at_or_after(step, to)
                || !crate::ledger::covers(std::slice::from_ref(target), &record.unit)
            {
                continue;
            }
            if self.ws.ledger().redone(at, &record.unit, step) {
                continue;
            }
            let live = self
                .ws
                .ledger()
                .current(&record.contract, &record.unit)
                .is_some_and(|current| {
                    current.key == record.key
                        && current.hash == record.hash
                        && current.step == record.step
                        && current.attempt == record.attempt
                });
            if !live || !seen.insert((record.contract.clone(), record.unit)) {
                continue;
            }
            let mut copy = record.clone();
            copy.status = Status::Rejected;
            rejected.push(copy);
        }
        for record in rejected {
            self.ws.ledger_mut().append(LogKind::Artifact { record })?;
        }
        Ok(())
    }
}
