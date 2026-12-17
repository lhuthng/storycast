//! Confirm: swallow everything but Enter/y and Esc/n.
use crate::tui::input::Flow;
use crate::tui::{
    app::App,
    input::{dispatch, dispatch_op},
    jobs::Job,
    screen::{Confirm, ConfirmAction, Screen},
    style::Level,
};
use bm_proto::{Op, OpRequest};
use crossterm::event::{KeyCode, KeyEvent};
use std::sync::atomic::Ordering;

pub(crate) async fn key_confirm(
    app: &mut App,
    c: Confirm,
    key: KeyEvent,
    http: &reqwest::Client,
    job_tx: &tokio::sync::mpsc::UnboundedSender<Job>,
) -> Flow {
    match key.code {
        // One stage folder, two answers: Enter points here, `m` also takes
        // the files along. The move needs the cluster quiet, so it is a job.
        KeyCode::Char('m') | KeyCode::Char('M')
            if matches!(c.action, ConfirmAction::StageDir { .. }) =>
        {
            app.screen = Screen::Normal;
            if let ConfirmAction::StageDir { change } = c.action {
                app.set_status(
                    Level::Info,
                    format!(
                        "{} folder: holding the cluster, then moving into {}…",
                        change.kind.label(),
                        change.to.display()
                    ),
                );
                dispatch(
                    app,
                    job_tx,
                    Job::MoveStageDir {
                        layout: app.layout.clone(),
                        api: app.api.clone(),
                        http: http.clone(),
                        kind: change.kind,
                        raw: change.raw,
                    },
                );
            }
        }
        KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
            // The download prompt returns to the picker/cast screen it was
            // asked from; every other confirmation lands on the dashboard.
            if !matches!(c.action, ConfirmAction::DownloadModels) {
                app.screen = Screen::Normal;
            }
            match c.action {
                ConfirmAction::Quit => return Flow::Quit,
                ConfirmAction::Provision { addr, force } => {
                    if let Some(m) = app.machine_by_addr(&addr).cloned() {
                        app.set_status(
                            Level::Info,
                            format!("provisioning {addr} in the background…"),
                        );
                        app.log_at(Level::Info, format!("[{addr}] provisioning started"));
                        dispatch(
                            app,
                            job_tx,
                            Job::Provision {
                                layout: app.layout.clone(),
                                api: app.api.clone(),
                                machine: m,
                                force,
                                rebuild_agent: true,
                                settings_key: app.ssh_defaults().key,
                                // The operator asked for this one by hand, so
                                cancel: None,
                            },
                        );
                    } else {
                        app.set_status(Level::Warn, format!("{addr} is no longer in the registry"));
                    }
                }
                ConfirmAction::AwsDown { provider, ids } => {
                    let n = ids.len();
                    dispatch(
                        app,
                        job_tx,
                        Job::CloudDown {
                            root: app.layout.root.clone(),
                            layout: app.layout.clone(),
                            api: app.api.clone(),
                            http: http.clone(),
                            req: crate::tui::jobs::DownReq {
                                provider,
                                ids,
                                machines: app.effective_machines(),
                            },
                        },
                    );
                    app.set_status(
                        Level::Info,
                        format!("terminating {n} box(es) — their records go with them"),
                    );
                }
                ConfirmAction::DropMachine { addr } => {
                    dispatch(
                        app,
                        job_tx,
                        Job::DropMachine {
                            api: app.api.clone(),
                            http: http.clone(),
                            addr,
                        },
                    );
                }
                ConfirmAction::RelinkMachine { old_addr } => {
                    let Some(m) = app.machine_by_addr(&old_addr).cloned() else {
                        app.set_status(
                            Level::Warn,
                            format!("{old_addr} is no longer in the registry"),
                        );
                        return Flow::Quit;
                    };
                    dispatch(
                        app,
                        job_tx,
                        Job::RelinkMachine {
                            layout: app.layout.clone(),
                            api: app.api.clone(),
                            http: http.clone(),
                            machine: m,
                        },
                    );
                    app.set_status(Level::Info, "relinking — reading the account…");
                }
                ConfirmAction::SwapVoice { character, voice } => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::SwapVoice,
                            character: Some(character.clone()),
                            voice: Some(voice.clone()),
                            ..Default::default()
                        },
                    );
                    app.set_status(
                        Level::Info,
                        format!(
                            "swapping {character} → {}…",
                            crate::tui::model::roster_label(app, &voice)
                        ),
                    );
                }
                ConfirmAction::ClaimVoice { character, voice } => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::ClaimVoice,
                            character: Some(character.clone()),
                            voice: Some(voice.clone()),
                            ..Default::default()
                        },
                    );
                    app.set_status(
                        Level::Info,
                        format!(
                            "{character} claims {} — the rest move off…",
                            crate::tui::model::roster_label(app, &voice)
                        ),
                    );
                }
                ConfirmAction::StopBackend => {
                    // Cluster-wide and slow (ssh sweeps) — a background job,
                    if let Some(flag) = app.start_cancel.take() {
                        flag.store(true, Ordering::Relaxed);
                    }
                    app.set_status(Level::Info, "stopping everything, everywhere…");
                    dispatch(
                        app,
                        job_tx,
                        Job::StopBackend {
                            layout: app.layout.clone(),
                            machines: app.effective_machines(),
                            api: app.api.clone(),
                            settings_key: app.ssh_defaults().key,
                        },
                    );
                }
                ConfirmAction::Reconcile => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::Reconcile,
                            ..Default::default()
                        },
                    );
                    app.set_status(
                        Level::Info,
                        "reconciling duplicate characters — watch events",
                    );
                }
                ConfirmAction::Merge { survivor, absorbed } => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::Merge,
                            survivor: Some(survivor.clone()),
                            absorbed: absorbed.clone(),
                            ..Default::default()
                        },
                    );
                    app.set_status(
                        Level::Info,
                        format!(
                            "merging {} into {survivor} — watch events",
                            absorbed.join(", ")
                        ),
                    );
                }
                ConfirmAction::StageDir { change } => match app.layout.apply_stage_dir(&change) {
                    Ok(())
                        if change.kind == bm_core::stage_dir::StageDir::Segments
                            && app.layout.audio_offline() =>
                    {
                        app.set_status(
                            Level::Warn,
                            format!(
                                "segment folder saved: {} - not reachable now; takes wait in {} \
                             and copy back when it returns",
                                change.to.display(),
                                app.layout.audio_holding().display()
                            ),
                        )
                    }
                    Ok(()) => app.set_status(
                        Level::Ok,
                        format!(
                            "{} folder saved: {} - the next {} lands here; \
                                 existing files stay where they were",
                            change.kind.label(),
                            change.to.display(),
                            change.kind.lands(),
                        ),
                    ),
                    Err(e) => app.set_status(Level::Error, format!("{e:#}")),
                },
                ConfirmAction::Rerender => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::Rerender,
                            ..Default::default()
                        },
                    );
                    app.set_status(Level::Info, "re-rendering everything — watch events");
                }
                ConfirmAction::Remerge => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::Remerge,
                            ..Default::default()
                        },
                    );
                    app.set_status(Level::Info, "requeueing every merge — render cache kept");
                }
                ConfirmAction::WipeSegments => {
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::WipeSegments,
                            ..Default::default()
                        },
                    );
                    app.set_status(Level::Info, "wiping cached takes — the finished mp3s stay");
                }
                ConfirmAction::ReleaseWorker {
                    worker,
                    count,
                    beating,
                    list,
                } => {
                    // `beating` *is* the force flag: releasing from a box that
                    dispatch_op(
                        app,
                        job_tx,
                        http,
                        OpRequest {
                            op: Op::Release,
                            worker: Some(worker.clone()),
                            force: Some(beating),
                            ..Default::default()
                        },
                    );
                    app.set_status(
                        Level::Info,
                        format!("releasing {count} row(s) from {worker} — watch the ledger"),
                    );
                    // Back to the ledger, not the dashboard: the rows leaving
                    app.screen = Screen::Tasks(list);
                }
                ConfirmAction::DownloadModels => {
                    app.screen = app.back_out();
                    app.model_downloading = true;
                    dispatch(
                        app,
                        job_tx,
                        Job::DownloadModels {
                            layout: app.layout.clone(),
                        },
                    );
                    app.set_status(
                        Level::Info,
                        "downloading the TTS model — the event log says when it lands",
                    );
                }
                ConfirmAction::SoundRemove(r) => {
                    // Sets the screen itself: answering this dialog returns to
                    if crate::tui::input::sound::apply_removal(app, r.layer, &r.name, r.view) {
                        // A clip left the registry, so a published chapter that
                        dispatch_op(
                            app,
                            job_tx,
                            http,
                            OpRequest {
                                op: Op::SoundChanged,
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }
        // Back to whatever raised the dialog, not to the dashboard. Every
        KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
            app.screen = app.back_out();
            app.set_status(Level::Info, "cancelled — nothing changed");
        }
        _ => {}
    }
    Flow::KeepRunning
}
