//! A plan and what a run did, as op output and as one summary line.

use super::*;

const STATES: [State; 7] = [
    State::Current,
    State::Stale,
    State::Missing,
    State::Waiting,
    State::Failed,
    State::Unavailable,
    State::Skipped,
];

/// A plan, and what a run did with it, as the op's output. The steps this
/// build cannot run are counted, not listed.
pub fn output(plan: &Plan, report: Option<&Report>) -> Value {
    let mut counts = Map::new();
    for state in STATES {
        if state == State::Skipped {
            continue;
        }
        counts.insert(
            state.name().to_owned(),
            json!(plan.jobs.iter().filter(|job| job.state == state).count()),
        );
    }
    let skipped = plan
        .jobs
        .iter()
        .filter(|job| job.state == State::Skipped)
        .count();
    if skipped > 0 {
        counts.insert("skipped".to_owned(), json!(skipped));
    }
    let mut out = json!({
        "chapters": plan.chapters.iter().enumerate().map(|(at, id)| json!({
            "ordinal": plan.first_ordinal as usize + at,
            "id": id.to_string(),
        })).collect::<Vec<_>>(),
        "jobs": plan.jobs.iter().filter(|job| job.state != State::Unavailable).map(job_output).collect::<Vec<_>>(),
        "counts": counts,
    });
    if let Some(outline) = &plan.outline {
        out.as_object_mut()
            .expect("built as an object")
            .insert("outline".to_owned(), job_output(outline));
    }
    if let Some(cast) = &plan.cast {
        out.as_object_mut()
            .expect("built as an object")
            .insert("cast".to_owned(), job_output(cast));
    }
    if let Some(report) = report {
        let object = out.as_object_mut().expect("built as an object");
        object.insert("ran".to_owned(), json!(report.ran));
        object.insert("workers".to_owned(), json!(report.workers));
        object.insert("stopped_by".to_owned(), json!(report.stopped_by));
        object.insert(
            "failed".to_owned(),
            json!(report
                .failed
                .iter()
                .map(|(unit, failure)| json!({
                    "unit": unit.to_string(),
                    "step": failure.blame,
                    "kind": failure.kind,
                    "code": failure.code,
                    "why": failure.why,
                }))
                .collect::<Vec<_>>()),
        );
        object.insert(
            "stopped".to_owned(),
            report
                .stopped
                .as_ref()
                .map_or(Value::Null, |(unit, failure)| {
                    json!({
                        "unit": unit.to_string(),
                        "step": failure.blame,
                        "kind": failure.kind,
                        "code": failure.code,
                        "why": failure.why,
                    })
                }),
        );
        object.insert("log".to_owned(), json!(report.logs));
    }
    out
}

/// One line on what a run holds, or on what it did.
pub fn summary(plan: &Plan, report: Option<&Report>) -> String {
    let chapters = plan.chapters.len();
    match report {
        None => {
            if let Some(job) = plan
                .outline
                .as_ref()
                .filter(|job| job.state != State::Current)
            {
                return format!(
                    "crawl.discover on the book is {}; its chapters are unknown until it runs",
                    job.state.name()
                );
            }
            let counts = STATES
                .iter()
                .filter(|state| **state != State::Skipped)
                .filter_map(|state| {
                    let n = plan.jobs.iter().filter(|job| job.state == *state).count();
                    (n > 0).then(|| format!("{n} {}", state.name()))
                })
                .collect::<Vec<_>>()
                .join(", ");
            let counts = if counts.is_empty() {
                "no jobs".to_owned()
            } else {
                counts
            };
            let skipped = plan
                .jobs
                .iter()
                .filter(|job| job.state == State::Skipped)
                .count();
            let tail = if skipped > 0 {
                format!("; {skipped} skipped")
            } else {
                String::new()
            };
            let cast = plan
                .cast
                .as_ref()
                .map(|job| format!("; cast {}", job.state.name()))
                .unwrap_or_default();
            format!(
                "{chapters} chapter{}, {} jobs: {counts}{tail}{cast}",
                if chapters == 1 { "" } else { "s" },
                plan.jobs.len() - skipped
            )
        }
        // The book's own job stopped the run before a chapter was planned.
        Some(report)
            if report
                .stopped
                .as_ref()
                .is_some_and(|(unit, _)| *unit == Unit::Book) =>
        {
            let (_, failure) = report.stopped.as_ref().expect("checked above");
            format!("stopped at {} in the book: {failure}", failure.blame)
        }
        Some(report) => {
            if let Some((_, failure)) = report.failed.iter().find(|(unit, _)| *unit == Unit::Book) {
                return format!("crawl.discover on the book failed: {failure}");
            }
            if report.stopped.is_none() && report.stopped_by.is_some() {
                return format!(
                    "stopped by a stop op after {} ran, {} failed",
                    report.ran,
                    report.failed.len()
                );
            }
            match &report.stopped {
                Some((unit, failure)) => {
                    format!("stopped at {} in {unit}: {failure}", failure.blame)
                }
                None => format!(
                    "{chapters} chapter{}: {} ran, {} failed",
                    if chapters == 1 { "" } else { "s" },
                    report.ran,
                    report.failed.len()
                ),
            }
        }
    }
}

fn job_output(job: &Job) -> Value {
    let mut out = Map::new();
    out.insert("ordinal".to_owned(), json!(job.ordinal));
    out.insert("unit".to_owned(), json!(job.unit.to_string()));
    out.insert("step".to_owned(), json!(job.step));
    out.insert("state".to_owned(), json!(job.state));
    if let Some(key) = job.key {
        out.insert("key".to_owned(), json!(key));
    }
    out.insert("attempts".to_owned(), json!(job.attempts));
    out.insert("asks".to_owned(), json!(job.asks));
    if let Some(failure) = &job.failure {
        out.insert("failure".to_owned(), json!(failure));
    }
    Value::Object(out)
}
