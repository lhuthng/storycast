use super::*;

/// One part of the text, asked again until a gate accepts it or its asks run out.
#[allow(clippy::too_many_arguments)]
pub(super) fn part(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    provider: &Provider,
    part_no: u16,
    of: usize,
    input: &Value,
    said: &SaidBy,
) -> Result<Parted> {
    let budget = asks(r.ws.settings(), frame.step);
    let ledger = r.ws.ledger();
    let prior = ledger
        .events()
        .iter()
        .enumerate()
        .filter(|(at, event)| {
            matches!(
                &event.kind,
                LogKind::Call {
                    unit,
                    step,
                    part,
                    key,
                    verdict: Action::Retry,
                    ..
                } if *unit == *frame.unit
                    && *step == frame.step
                    && *part == part_no
                    && *key == frame.key
                    && !ledger.redone(*at, frame.unit, frame.step)
            )
        })
        .count() as u32;
    let mut attempt = prior + 1;
    let mut feedback: Vec<String> = Vec::new();
    let mut prev_answer: Option<String> = None;
    loop {
        if attempt > budget {
            return Ok(Parted::Fail(Failure::new(
                FailureKind::Content,
                "asks_spent",
                format!("{budget} asks spent on {} part {part_no}", frame.step),
                frame.step,
                attempt,
            )));
        }
        let part_frame = with_part(frame, attempt, &feedback, input, part_no as u32);
        let system = match system_message(r, provider, &part_frame, said) {
            Ok(system) => system,
            Err(failure) => return Ok(Parted::Fail(failure)),
        };
        let mut user = format!(
            "Text (part {part_no} of {of}):\n{}",
            input.get("text").and_then(Value::as_str).unwrap_or("")
        );
        if let Some(previous) = &prev_answer {
            let refused = feedback.last().cloned().unwrap_or_default();
            user.push_str(&format!(
                "\n\nYour previous answer:\n{previous}\n\nIt was refused: {refused}"
            ));
        }
        feedback_tail(&mut user, frame.feedback);
        let messages = vec![
            Message {
                role: "system".to_owned(),
                content: system,
            },
            Message {
                role: "user".to_owned(),
                content: user,
            },
        ];
        let mut spec = provider.spec(frame.step);
        let request = json!({
            "model": spec.model,
            "temperature": spec.temperature,
            "max_out": spec.max_out,
            "reasoning": spec.reasoning,
        });
        let request = match r.maps(&part_frame, Hook::Request, request, said) {
            Ok(value) => value,
            Err(failure) => return Ok(Parted::Fail(failure)),
        };
        if let Some(model) = request.get("model").and_then(Value::as_str) {
            spec.model = Some(model.to_owned());
        }
        if let Some(temperature) = request.get("temperature").and_then(Value::as_f64) {
            spec.temperature = temperature;
        }
        if let Some(max_out) = request.get("max_out").and_then(Value::as_u64) {
            spec.max_out = max_out.min(u32::MAX as u64) as u32;
        }
        if let Some(reasoning) = request.get("reasoning").and_then(Value::as_u64) {
            spec.reasoning = reasoning.min(u32::MAX as u64) as u32;
        }
        let secret = provider.api_key.clone().or_else(|| {
            provider
                .endpoint
                .auth
                .as_ref()
                .and_then(|auth| r.ws.secrets().get(&auth.secret))
        });
        let answer = match provider::call(
            provider,
            secret.as_deref(),
            &spec,
            frame.step,
            &messages,
            None,
        ) {
            Ok(answer) => answer,
            Err(failure) if failure.kind == FailureKind::Content => {
                let refused = match failure.code.as_str() {
                    "no_answer" => "The answer was not one JSON value.".to_owned(),
                    "truncated" => "The answer was cut off; answer more shortly.".to_owned(),
                    _ => failure.why.clone(),
                };
                let model = spec.model.clone().unwrap_or_default();
                let blob = call_blob(&model, &spec, &messages)?;
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &model,
                    0,
                    0,
                    0.0,
                    &blob,
                    &failure.why,
                    Action::Retry,
                )?;
                feedback = vec![refused];
                prev_answer = Some(String::new());
                attempt += 1;
                continue;
            }
            Err(failure) => return Ok(Parted::Fail(failure)),
        };
        let raw = answer.json.clone();
        let cost = answer.tokens_in as f64 / 1_000_000.0 * provider.cost.r#in
            + answer.tokens_out as f64 / 1_000_000.0 * provider.cost.out;
        let blob = call_blob(&answer.model, &spec, &messages)?;
        let output = match r.maps(&part_frame, Hook::Post, raw, said) {
            Ok(output) => output,
            Err(failure) => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Retry,
                )?;
                return Ok(Parted::Fail(failure));
            }
        };
        if !output.is_object() {
            r.ws.ledger_mut().append(LogKind::Verdict {
                unit: *frame.unit,
                step: frame.step,
                attempt,
                key: frame.key,
                action: Action::Retry,
                code: Some("part_output".to_owned()),
                why: Some("a part's output is an object".to_owned()),
                by: None,
            })?;
            record_call(
                r,
                frame,
                part_no,
                attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Retry,
            )?;
            feedback = vec!["a part's output is an object".to_owned()];
            prev_answer = Some(answer.text.clone());
            attempt += 1;
            continue;
        }
        let mut more = Vec::new();
        let verdict = match r.gate(&part_frame, &output, said, &mut more) {
            Ok(verdict) => verdict,
            Err(failure) => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Retry,
                )?;
                return Ok(Parted::Fail(failure));
            }
        };
        match verdict.action {
            Action::Next => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Next,
                )?;
                return Ok(Parted::Value(output, more));
            }
            Action::Retry => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Retry,
                )?;
                feedback = vec![verdict.feedback.unwrap_or_default()];
                prev_answer = Some(answer.text.clone());
                attempt += 1;
            }
            Action::Back => {
                record_call(
                    r,
                    &part_frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Back,
                )?;
                if decl(frame.step).writes_parts {
                    keep_parts(
                        r,
                        &part_frame,
                        Status::Rejected,
                        &[(part_no as usize, output.clone())],
                        Vec::new(),
                    )?;
                } else {
                    r.keep(&part_frame, Status::Rejected, &output, Vec::new())?;
                }
                let outcome = r.resolve_back(&part_frame, verdict.feedback)?;
                r.take_logs(&part_frame, said);
                return Ok(Parted::Done(outcome));
            }
            Action::Exit => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Exit,
                )?;
                return Ok(Parted::Fail(Failure::new(
                    FailureKind::Permanent,
                    verdict.code.unwrap_or_default(),
                    verdict.why.unwrap_or_default(),
                    frame.step,
                    attempt,
                )));
            }
        }
    }
}

