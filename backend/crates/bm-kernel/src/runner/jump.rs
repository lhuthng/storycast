//! Following a jump: rejecting the target's live artifacts and recording the
//! jump with its feedback (spec §8).

use super::*;
use anyhow::Context;

use crate::ledger::at_or_after;

impl Runner<'_> {
    /// Records a jump: the target's live artifacts are rejected, the jump is
    /// appended, and the stored Bible is rebuilt; a spent jump fails.
    pub(super) fn resolve_jump(
        &mut self,
        frame: &Frame<'_>,
        to: StepId,
        feedback: Option<String>,
    ) -> Result<Outcome> {
        let jump = self
            .chain
            .jumps(frame.step)
            .iter()
            .find(|jump| jump.to == to)
            .copied()
            .expect("a jump the gate checked");
        let target = match jump.scope {
            Scope::Part => *frame.unit,
            Scope::Chapter => Unit::Chapter {
                id: frame
                    .unit
                    .chapter()
                    .context("a chapter jump starts on a chapter or part")?,
            },
        };
        let feedback = feedback.unwrap_or_default();
        if self.ws.ledger().jumps_from(frame.step, jump.to, &target) >= jump.times {
            return Ok(Outcome::Fail(Failure::new(
                FailureKind::Permanent,
                "jump_spent",
                format!("{} on {} already jumped to {}", frame.step, target, jump.to),
                frame.step,
                frame.attempt,
            )));
        }
        self.reject_target(&target, jump.to)?;
        self.ws.ledger_mut().append(LogKind::Jump {
            unit: target,
            from: frame.step,
            to: jump.to,
            feedback: feedback.clone(),
        })?;
        crate::bible::rebuild(self.ws)?;
        Ok(Outcome::Jump {
            to: jump.to,
            scope: jump.scope,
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
            let step_reached = match target {
                Unit::Chapter { .. } => at_or_after(step, to),
                _ => step == to,
            };
            if !step_reached || !crate::ledger::covers(std::slice::from_ref(target), &record.unit) {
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
