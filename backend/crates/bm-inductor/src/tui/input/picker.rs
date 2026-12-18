//! Voice picker: two-stage filter, arrows-only movement.
use crate::tui::input::Flow;
use crate::tui::{
    app::App,
    input::audition::{pick_current, pick_pointed},
    jobs::Job,
    model::{
        display_name, filtered_characters, filtered_voices, settle_cursor, settle_cursor_back,
    },
    screen::{Confirm, ConfirmAction, PickStage, Picker, Screen, TextKind, TextPrompt},
    style::Level,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Last valid cursor for the rows on screen right now, per stage.
fn list_len(app: &App, p: &Picker) -> usize {
    let n = match p.stage {
        PickStage::Character => filtered_characters(app, &p.filter).len(),
        PickStage::Voice => filtered_voices(app, &p.filter).len(),
    };
    n.saturating_sub(1)
}

pub(crate) async fn key_picker(
    app: &mut App,
    picker: Picker,
    key: KeyEvent,
    http: &reqwest::Client,
    job_tx: &tokio::sync::mpsc::UnboundedSender<Job>,
) -> Flow {
    let mut p = picker;
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc => match p.stage {
            PickStage::Voice if p.filter_focus => {
                // Blurred, not stepped back: a second Esc goes back.
                p.filter_focus = false;
                app.set_status(
                    Level::Info,
                    "audition keys — t segment · T pointed voice · ^T another segment",
                );
                app.screen = Screen::Pick(p);
            }
            PickStage::Voice => {
                p.stage = PickStage::Character;
                p.filter.clear();
                p.cursor = 0;
                p.scroll = 0;
                app.screen = Screen::Pick(p);
            }
            PickStage::Character => {
                // Back to whatever opened the picker — the cast overview, the
                app.screen = app.back_out();
                app.set_status(Level::Info, "cancelled — nothing changed");
            }
        },
        KeyCode::Char('R') => {
            app.load_roster(job_tx, http);
        }
        KeyCode::Char(':') => {
            // The command line works here too — this is where the
            app.command_return = Some(Screen::Pick(p));
            app.screen = Screen::Text(TextPrompt::new(
                TextKind::Command,
                ":",
                "command — :current :try :another audition, or any word (:help)",
                "",
            ));
            app.set_status(Level::Info, "command mode — Enter runs it, Esc closes");
        }
        KeyCode::Enter => {
            match p.stage {
                PickStage::Character => {
                    let list = filtered_characters(app, &p.filter);
                    let chosen = list
                        .get(p.cursor)
                        .cloned()
                        .unwrap_or_else(|| p.filter.trim().to_string());
                    if chosen.is_empty() {
                        app.set_status(Level::Error, "pick a character, or type a new name first");
                    } else {
                        // Resume on the locked sentence when this character has
                        p.line = app.locked_lines.get(&chosen).cloned();
                        p.character = chosen;
                        p.stage = PickStage::Voice;
                        p.filter.clear();
                        // Row 0 is the first group heading, so opening on 0
                        p.cursor = settle_cursor(&filtered_voices(app, &p.filter), 0);
                        p.scroll = 0;
                        // Step 2 opens in audition focus: t/T/^T play first,
                        p.filter_focus = false;
                        // Step 2 is where auditions run from, and building the
                        app.ensure_lines(job_tx);
                        app.screen = Screen::Pick(p);
                    }
                }
                PickStage::Voice => {
                    let list = filtered_voices(app, &p.filter);
                    match list
                        .get(settle_cursor(&list, p.cursor))
                        .and_then(|r| r.voice())
                    {
                        None => app.set_status(Level::Error, "no voice selected"),
                        Some(v) => {
                            // Lock the speech the voice is picked on: the
                            if let Some(l) = &p.line {
                                app.locked_lines.insert(p.character.clone(), l.clone());
                            }
                            app.screen = Screen::Confirm(Confirm {
                                title: "Confirm voice swap".into(),
                                danger: true,
                                body: vec![
                                    format!(
                                        "Repoint “{}” from its current voice to “{}”.",
                                        p.character,
                                        display_name(v)
                                    ),
                                    String::new(),
                                    "This deletes only that speaker's cached segments, drops the"
                                        .into(),
                                    "stale mp3s for the affected chapters and requeues render +"
                                        .into(),
                                    "merge. Every other character keeps its cache.".into(),
                                ],
                                action: ConfirmAction::SwapVoice {
                                    character: p.character.clone(),
                                    voice: v.name.clone(),
                                },
                            });
                        }
                    }
                }
            }
        }
        // `t`: a rendered segment on the current voice, cached or synthesized.
        KeyCode::Char('t') if p.stage == PickStage::Voice && !p.filter_focus && !ctrl && !alt => {
            pick_current(app, job_tx, http, &mut p);
            app.screen = Screen::Pick(p);
        }
        // `T`: the held line, rendered with the voice under the cursor.
        KeyCode::Char('T') if p.stage == PickStage::Voice && !p.filter_focus && !ctrl && !alt => {
            pick_pointed(app, job_tx, http, &mut p, false);
            app.screen = Screen::Pick(p);
        }
        // Movement is arrows only. `j`/`k` used to move too, which meant a
        // Character rows have no headings, so only the voice stage settles
        // against the voice list; settling a character cursor against it is
        // what stranded row 0.
        KeyCode::Up => {
            // Backwards over a heading, not forwards onto it: from the first
            p.cursor = p.cursor.saturating_sub(1);
            if p.stage == PickStage::Voice {
                p.cursor = settle_cursor_back(&filtered_voices(app, &p.filter), p.cursor);
            }
            app.screen = Screen::Pick(p);
        }
        KeyCode::Down => {
            // Clamped: the highlight must never leave the list, or Down
            let last = list_len(app, &p);
            p.cursor = (p.cursor + 1).min(last);
            if p.stage == PickStage::Voice {
                p.cursor = settle_cursor(&filtered_voices(app, &p.filter), p.cursor);
            }
            app.screen = Screen::Pick(p);
        }
        KeyCode::PageUp => {
            p.cursor = p.cursor.saturating_sub(8);
            if p.stage == PickStage::Voice {
                p.cursor = settle_cursor_back(&filtered_voices(app, &p.filter), p.cursor);
            }
            app.screen = Screen::Pick(p);
        }
        KeyCode::PageDown => {
            let last = list_len(app, &p);
            p.cursor = (p.cursor + 8).min(last);
            if p.stage == PickStage::Voice {
                p.cursor = settle_cursor(&filtered_voices(app, &p.filter), p.cursor);
            }
            app.screen = Screen::Pick(p);
        }
        KeyCode::Backspace => {
            // Editing the filter focuses it: a blurred Backspace means the
            if p.stage == PickStage::Voice {
                p.filter_focus = true;
            }
            p.filter.pop();
            p.cursor = if p.stage == PickStage::Voice {
                settle_cursor(&filtered_voices(app, &p.filter), 0)
            } else {
                0
            };
            p.scroll = 0;
            app.screen = Screen::Pick(p);
        }
        KeyCode::Char(c) if ctrl => {
            match c {
                'u' => {
                    p.filter.clear();
                    p.cursor = if p.stage == PickStage::Voice {
                        settle_cursor(&filtered_voices(app, &p.filter), 0)
                    } else {
                        0
                    };
                    p.scroll = 0;
                    if p.stage == PickStage::Voice {
                        p.filter_focus = true;
                    }
                }
                // `^R` focuses the filter explicitly — the quiet twin of
                'r' | 'R' if p.stage == PickStage::Voice => {
                    p.filter_focus = true;
                    app.set_status(
                        Level::Info,
                        "filter focused — every letter types · Esc back to audition keys",
                    );
                }
                'r' => {
                    app.load_roster(job_tx, http);
                }
                // `^T`: another rendered segment on the speaker's own voice.
                't' | 'T' if p.stage == PickStage::Voice && !p.filter_focus => {
                    pick_pointed(app, job_tx, http, &mut p, true);
                }
                _ => {}
            }
            app.screen = Screen::Pick(p);
        }
        KeyCode::Char(c) if !alt => {
            // Any other letter focuses the filter and types: the filter is
            if p.stage == PickStage::Voice {
                p.filter_focus = true;
            }
            p.filter.push(c);
            p.cursor = if p.stage == PickStage::Voice {
                settle_cursor(&filtered_voices(app, &p.filter), 0)
            } else {
                0
            };
            p.scroll = 0;
            app.screen = Screen::Pick(p);
        }
        _ => {}
    }
    Flow::KeepRunning
}
