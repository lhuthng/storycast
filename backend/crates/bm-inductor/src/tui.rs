//! Live cluster dashboard: machines, workers, tasks, events.

pub(crate) mod app;
pub(crate) mod audio;
pub(crate) mod audition;
pub(crate) mod clipboard;
pub(crate) mod crawl;
pub(crate) mod draw;
pub(crate) mod input;
pub(crate) mod jobs;
pub(crate) mod layout;
pub(crate) mod model;
pub(crate) mod screen;
pub(crate) mod sound;
pub(crate) mod style;
#[cfg(test)]
mod tests;

/// Event scrollback depth. Older lines fall off the top.
pub(crate) const EVENT_CAP: usize = 500;
/// `/api/state` poll period, in 200 ms ticks.
pub(crate) const REFRESH_TICKS: u64 = 4;

use crate::tui::{
    app::App,
    draw::draw,
    input::{dispatch, dispatch_op, handle_key, mouse::handle_mouse, Flow},
    jobs::DoneKind,
    jobs::{fetch_state, run_jobs, Ev, Job},
    model::reported_alias,
    style::{seen_label, worker_alias, Conn, Level},
};
use bm_core::Layout;
use bm_proto::{Heartbeat, Machine, Op, OpRequest, Task, TaskState};
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::time::Duration;

pub async fn run(api: &str, layout: Layout) -> anyhow::Result<()> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    // Enable capture through the initialized backend. Some terminals flush
    execute!(terminal.backend_mut(), EnableMouseCapture)?;
    let result = run_loop(api, layout, &mut terminal).await;
    // Always restore the terminal, even when the loop returned an error —
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    result
}

async fn run_loop(
    api: &str,
    layout: Layout,
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
) -> anyhow::Result<()> {
    let mut app = App::new(api);
    app.layout = layout;
    // Read once here, not per frame: the footer shows it, and the footer is
    app.profile = bm_core::profile::in_force(&app.layout).ok();
    app.http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        // The inductor is a LAN service — loopback for a solo run, a private
        .no_proxy()
        .build()?;
    let http = app.http.clone();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Ev>();
    let (job_tx, job_rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    tokio::spawn(run_jobs(job_rx, tx.clone()));

    // Redraw gate: an idle dashboard has nothing new to draw. Redraw on
    let mut last_draw = std::time::Instant::now();

    // State poller: `/api/state` is fetched off the UI task and delivered over
    let poll_http = http.clone();
    let poll_api = app.api.clone();
    let poll_tx = tx.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(REFRESH_TICKS * 200));
        // A whole-book state can take longer than the period to answer: the
        // next poll then waits its full turn instead of firing straight away,
        // so the dashboard keeps one request in flight rather than a pile.
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            // Said *before* the fetch, so the footer names what the dashboard
            // is waiting for rather than showing a still frame.
            if poll_tx.send(Ev::PollStart).is_err() {
                return;
            }
            // The first tick fires immediately, so the dashboard fills without
            if poll_tx
                .send(Ev::State(fetch_state(&poll_http, &poll_api).await))
                .is_err()
            {
                return; // the UI is gone
            }
        }
    });

    // Nothing is fetched here: the poller's first tick is immediate, so the
    // opening frame is drawn at once and fills in behind the operator.
    loop {
        let mut dirty = last_draw.elapsed() >= Duration::from_secs(1);
        while let Ok(ev) = rx.try_recv() {
            dirty = true;
            // A finished add-sample refreshes a showing roster, so the new
            let reload_roster = matches!(ev, Ev::Done(DoneKind::ReloadRoster));
            // A workspace switch or profile load moved the tree under us:
            let relayout = matches!(ev, Ev::Done(DoneKind::Relayout));
            // A voice write rewrites the cast, and the picker and cast screen
            // are looking at it. `:v` (Voices) may refill gaps, so refresh it
            // too.
            let recast = matches!(
                &ev,
                Ev::Done(DoneKind::Op { op, ok: true, .. })
                    if matches!(op, Op::SwapVoice | Op::ClaimVoice | Op::Voices)
            );
            let had_roster = app.roster.is_some();
            app.apply(ev);
            if (reload_roster || recast) && had_roster {
                app.load_roster(&job_tx, &http);
            }
            if relayout {
                app.relayout(&job_tx, &http);
            }
        }
        if event::poll(Duration::from_millis(200))? {
            dirty = true;
            match event::read()? {
                Event::Mouse(mouse) => {
                    if handle_mouse(&mut app, mouse, &http, &job_tx).await == Flow::Quit {
                        break;
                    }
                }
                // Terminals that report key release would otherwise fire every
                Event::Key(key)
                    if key.kind == KeyEventKind::Press
                        && handle_key(&mut app, key, &http, &job_tx).await == Flow::Quit =>
                {
                    break;
                }
                _ => {}
            }
        }
        // The key handler cannot reach the terminal, so `m` leaves its intent on
        if std::mem::take(&mut app.mouse_toggle) {
            let r = if app.mouse_capture {
                execute!(terminal.backend_mut(), EnableMouseCapture)
            } else {
                execute!(terminal.backend_mut(), DisableMouseCapture)
            };
            // A terminal that refuses the mode change is not a reason to kill a
            if let Err(e) = r {
                app.set_status(Level::Warn, format!("mouse mode unchanged: {e}"));
            }
        }
        app.tick += 1;
        // A `B` start left boxes to catch up. One job each, deliberately: the
        if let Some((machines, cancel)) = app.pending_catchup.take() {
            let settings_key = app.ssh_defaults().key;
            // Read once, before the loop: `dispatch` needs `&mut app`, so the
            let (layout, api) = (app.layout.clone(), app.api.clone());
            for machine in machines {
                if dispatch(
                    &mut app,
                    &job_tx,
                    Job::Provision {
                        layout: layout.clone(),
                        api: api.clone(),
                        machine,
                        force: false,
                        rebuild_agent: false,
                        settings_key: settings_key.clone(),
                        cancel: Some(cancel.clone()),
                    },
                ) {
                    // `dispatch` sets `next_job_id` to the id it just handed
                    app.catchup_jobs.push(app.next_job_id);
                }
            }
            // The start sequence is not over: those boxes are still joining.
            if !app.catchup_jobs.is_empty() {
                app.backend_start_outstanding = true;
            }
        }
        // A launched box whose address just arrived onboards itself.
        if !app.pending_onboard.is_empty() {
            let machines = std::mem::take(&mut app.pending_onboard);
            let settings_key = app.ssh_defaults().key;
            let (layout, api) = (app.layout.clone(), app.api.clone());
            for machine in machines {
                // Recorded before the dispatch, not after: the point of the set
                app.onboarded.insert(machine.addr.clone());
                app.set_status(
                    Level::Info,
                    format!("[{}] address assigned — onboarding it", machine.addr),
                );
                dispatch(
                    &mut app,
                    &job_tx,
                    Job::Provision {
                        layout: layout.clone(),
                        api: api.clone(),
                        machine,
                        force: false,
                        rebuild_agent: true,
                        settings_key: settings_key.clone(),
                        cancel: None,
                    },
                );
            }
        }
        // A `B` start asked for work: fire it once the poller reports the
        if app.conn == Conn::Up {
            if let Some((start, count)) = app.pending_enqueue.take() {
                dispatch_op(
                    &mut app,
                    &job_tx,
                    &http,
                    OpRequest {
                        op: Op::Translate,
                        start: Some(start),
                        count: Some(count),
                        ..Default::default()
                    },
                );
                dirty = true;
            }
        }
        if dirty {
            terminal.draw(|f| draw(f, &mut app))?;
            last_draw = std::time::Instant::now();
        }
    }
    Ok(())
}

/// One plain-text snapshot of the cluster, then exit.
pub async fn snapshot(api: &str) -> anyhow::Result<()> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        // Same as the dashboard's client above: the inductor is on loopback or
        .no_proxy()
        .build()?;
    let base = api.trim_end_matches('/');
    let v: serde_json::Value = http
        .get(format!("{base}/api/state"))
        .send()
        .await?
        .json()
        .await?;

    let mut machines: Vec<Machine> =
        serde_json::from_value(v.get("machines").cloned().unwrap_or_default()).unwrap_or_default();
    let mut beats: Vec<Heartbeat> =
        serde_json::from_value(v.get("beats").cloned().unwrap_or_default()).unwrap_or_default();
    let mut tasks: Vec<Task> =
        serde_json::from_value(v.get("tasks").cloned().unwrap_or_default()).unwrap_or_default();
    machines.sort_by(|a, b| a.addr.cmp(&b.addr));
    beats.sort_by(|a, b| a.worker_id.cmp(&b.worker_id));
    tasks.sort_by_key(|t| (t.chapter, t.stage));

    println!("cluster @ {base}");
    println!("\nmachines ({})", machines.len());
    if machines.is_empty() {
        println!("  none — add one with: bm-inductor provision --addr <ip>");
    }
    for m in &machines {
        let now = bm_proto::now_secs();
        let workers = beats
            .iter()
            .filter(|b| b.addr == m.addr && now.saturating_sub(b.ts) < 90)
            .count();
        println!(
            "  {:<15} {:<13} workers={:<3} tts={:<22} seen={}",
            m.addr,
            m.state.as_str(),
            workers,
            m.tts_url.clone().unwrap_or_else(|| "-".into()),
            seen_label(m)
        );
        if !m.note.trim().is_empty() {
            println!("      note: {}", m.note.replace('\n', " "));
        }
    }

    println!("\nworkers ({})", beats.len());
    if beats.is_empty() {
        println!("  none — start one with: bm-agent worker --inductor <this host>");
    }
    for b in &beats {
        let name = reported_alias(&beats, &b.worker_id)
            .unwrap_or_else(|| worker_alias(&b.worker_id).0)
            .to_string();
        println!(
            "  {:<14} {:<8} ch{:<4} {:>3}%  {:<28} eta={}",
            name,
            b.stage.map(|s| s.as_str()).unwrap_or("-"),
            b.chapter
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".into()),
            (b.progress.clamp(0.0, 1.0) * 100.0).round() as u32,
            b.activity,
            b.eta_secs
                .map(bm_core::eta::human)
                .unwrap_or_else(|| "-".into())
        );
    }

    println!("\ntasks");
    match v.get("counts").and_then(|c| c.as_object()) {
        None => println!("  no task data"),
        Some(obj) if obj.is_empty() => println!("  none queued"),
        Some(obj) => {
            let mut stages: Vec<&String> = obj.keys().collect();
            stages.sort();
            for st in stages {
                let c = &obj[st.as_str()];
                let get = |k: &str| c.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
                let total: u64 = c
                    .as_object()
                    .map(|m| m.values().filter_map(|x| x.as_u64()).sum())
                    .unwrap_or(0);
                println!(
                    "  {st:<8} {}/{} done  {} open  {} failed  {} shelved",
                    get("done"),
                    total,
                    total
                        .saturating_sub(get("done"))
                        .saturating_sub(get("shelved")),
                    get("failed"),
                    get("shelved")
                );
            }
        }
    }
    let shelved: Vec<String> = {
        let mut s: Vec<String> = tasks
            .iter()
            .filter(|t| t.state == TaskState::Shelved)
            .map(|t| format!("{}:{}", t.stage, t.chapter))
            .collect();
        s.sort();
        s.dedup();
        s
    };
    if !shelved.is_empty() {
        println!("  shelved: {}", shelved.join(" "));
    }
    Ok(())
}
