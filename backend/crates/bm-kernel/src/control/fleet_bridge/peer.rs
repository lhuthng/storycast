//! One joined worker peer connection and its control-message loop.

use anyhow::Result;
use bm_protocol::{
    AutoOffPolicy, ControlEvent, LogLevel, LogRecord, LogSource, PriorityChain, TaskPriorityEntry,
    TaskState, WorkerSummary,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

use crate::fleet::BridgeWorkerEvent;
use crate::logbus::LogBus;
use crate::protocol::{self, Message, INTERFACE};
use crate::wire::{self, Frame};

use super::{forward_event, LiveLink, LivePeer};

#[allow(clippy::too_many_arguments)]
pub(super) fn serve_peer(
    stream: TcpStream,
    tls_cfg: Arc<rustls::ServerConfig>,
    expected_secret: String,
    conductor_id: String,
    workers: Arc<RwLock<BTreeMap<String, WorkerSummary>>>,
    links: Arc<RwLock<BTreeMap<String, LiveLink>>>,
    peers: Arc<RwLock<BTreeMap<String, LivePeer>>>,
    disconnected: Arc<RwLock<BTreeSet<String>>>,
    active_tx: Arc<RwLock<Option<Sender<BridgeWorkerEvent>>>>,
    next_conn: Arc<AtomicU64>,
    events: broadcast::Sender<ControlEvent>,
    log_bus: LogBus,
) {
    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
    let mut link = match crate::tls::ServerLink::new(tls_cfg, stream, out_rx) {
        Ok(l) => l,
        Err(_) => return,
    };

    let Ok(Message::Hello {
        name,
        secret,
        interface,
        mut runtimes,
        prefer,
        max_jobs,
        version,
        capabilities,
        worker_id,
        priority_chain,
        disabled_steps,
        ..
    }) = protocol::receive(&mut link)
    else {
        return;
    };

    if !protocol::secret_matches(&secret, &expected_secret) {
        emit_log(
            &log_bus,
            &events,
            &conductor_id,
            None,
            Some(&name),
            "worker.refused",
            format!("@{name} refused: invalid join secret"),
        );
        let _ = send_raw(
            &out_tx,
            &Message::Refused {
                why: "invalid join secret".to_owned(),
            },
        );
        return;
    }
    if interface != INTERFACE {
        emit_log(
            &log_bus,
            &events,
            &conductor_id,
            None,
            Some(&name),
            "worker.refused",
            format!("@{name} refused: interface {interface} != {INTERFACE}"),
        );
        let _ = send_raw(
            &out_tx,
            &Message::Refused {
                why: format!("interface {interface} != {INTERFACE}"),
            },
        );
        return;
    }
    if send_raw(
        &out_tx,
        &Message::Welcome {
            interface: INTERFACE,
            heartbeat_ms: 15_000,
        },
    )
    .is_err()
    {
        return;
    }

    for cap in capabilities {
        if !runtimes.contains(&cap) {
            runtimes.push(cap);
        }
    }
    let wid = if worker_id.trim().is_empty() {
        format!("w_{name}")
    } else {
        worker_id
    };
    let mut chain = build_priority_chain(&runtimes);
    if !priority_chain.is_empty() {
        chain.reorder(&priority_chain);
    }
    for entry in &mut chain.entries {
        if disabled_steps.iter().any(|s| s == &entry.step) {
            entry.state = TaskState::Disabled;
        }
    }

    let is_unlinked = disconnected
        .read()
        .is_ok_and(|set| set.contains(&wid));
    let mut backends = std::collections::BTreeMap::new();
    let mut capabilities = Vec::with_capacity(runtimes.len());
    for cap in runtimes {
        if let Some(rest) = cap.strip_prefix("backend:") {
            if let Some((engine, id)) = rest.split_once('=') {
                if !engine.is_empty() && !id.is_empty() {
                    backends.insert(engine.to_owned(), id.to_owned());
                    continue;
                }
            }
        }
        capabilities.push(cap);
    }

    let summary = WorkerSummary {
        worker_id: wid.clone(),
        alias: name.clone(),
        online: !is_unlinked,
        draining: false,
        capabilities,
        backends,
        priority_chain: chain,
        max_jobs,
        active_jobs: 0,
        active_step: None,
        active_tasks: Vec::new(),
        auto_off: AutoOffPolicy::default(),
        inspect_url: None,
        version: if version.is_empty() {
            crate::build_info::VERSION.to_owned()
        } else {
            version
        },
    };

    let effective_chain: Vec<String> = summary
        .priority_chain
        .entries
        .iter()
        .map(|e| e.step.clone())
        .collect();
    let effective_disabled: Vec<String> = summary
        .priority_chain
        .entries
        .iter()
        .filter(|e| e.state == TaskState::Disabled)
        .map(|e| e.step.clone())
        .collect();
    let conn_id = next_conn.fetch_add(1, Ordering::Relaxed) + 1;
    if let Ok(mut map) = links.write() {
        map.insert(
            wid.clone(),
            LiveLink {
                conn_id,
                tx: out_tx.clone(),
            },
        );
    }
    if let Ok(mut map) = peers.write() {
        map.insert(
            wid.clone(),
            LivePeer {
                conn_id,
                alias: name.clone(),
                runtimes: summary.capabilities.clone(),
                max_jobs,
                prefer: prefer.clone(),
                priority_chain: effective_chain.clone(),
                disabled_steps: effective_disabled.clone(),
                outbound: out_tx.clone(),
            },
        );
    }
    if let Ok(mut map) = workers.write() {
        map.insert(wid.clone(), summary.clone());
    }
    if !is_unlinked {
        forward_event(
            &active_tx,
            BridgeWorkerEvent::Joined {
                worker_id: wid.clone(),
                alias: name.clone(),
                runtimes: summary.capabilities.clone(),
                max_jobs,
                prefer,
                priority_chain: effective_chain,
                disabled_steps: effective_disabled,
                outbound: out_tx.clone(),
            },
        );
    }
    let _ = events.send(ControlEvent::WorkerUpdated(summary.clone()));
    emit_log(
        &log_bus,
        &events,
        &conductor_id,
        Some(&wid),
        Some(&name),
        "worker.join",
        format!("@{name} joined ({} capabilities)", summary.capabilities.len()),
    );

    let mut gone_why = "disconnected".to_owned();
    loop {
        let frame = match wire::read_frame(&mut link) {
            Ok(frame) => frame,
            Err(e) => {
                gone_why = e.to_string();
                break;
            }
        };
        match frame {
            Frame::Want(want) => {
                forward_event(
                    &active_tx,
                    BridgeWorkerEvent::Answer {
                        worker_id: wid.clone(),
                        want,
                    },
                );
            }
            Frame::Message(ref value) => {
                let Ok(msg) = serde_json::from_value::<Message>(value.clone()) else {
                    break;
                };
                match msg {
                    Message::Accepted => {
                        forward_event(
                            &active_tx,
                            BridgeWorkerEvent::Answer {
                                worker_id: wid.clone(),
                                want: Vec::new(),
                            },
                        );
                    }
                    Message::Beat { .. } => {
                        forward_event(
                            &active_tx,
                            BridgeWorkerEvent::Beat {
                                worker_id: wid.clone(),
                            },
                        );
                    }
                    Message::Cancelled { job } => {
                        forward_event(
                            &active_tx,
                            BridgeWorkerEvent::Cancelled {
                                worker_id: wid.clone(),
                                job,
                            },
                        );
                    }
                    Message::Capabilities {
                        mut runtimes,
                        capabilities,
                    } => {
                        for cap in &capabilities {
                            if !runtimes.contains(cap) {
                                runtimes.push(cap.clone());
                            }
                        }
                        if let Ok(mut map) = peers.write() {
                            if let Some(p) = map.get_mut(&wid) {
                                p.runtimes = runtimes.clone();
                                let order = p.priority_chain.clone();
                                let mut chain = build_priority_chain(&p.runtimes);
                                if !order.is_empty() {
                                    chain.reorder(&order);
                                }
                                p.priority_chain = chain.entries.iter().map(|e| e.step.clone()).collect();
                            }
                        }
                        forward_event(
                            &active_tx,
                            BridgeWorkerEvent::Capabilities {
                                worker_id: wid.clone(),
                                runtimes: runtimes.clone(),
                                capabilities,
                            },
                        );
                        let updated = {
                            workers.write().ok().and_then(|mut map| {
                                let w = map.get_mut(&wid)?;
                                w.capabilities = runtimes;
                                let order: Vec<String> = w
                                    .priority_chain
                                    .entries
                                    .iter()
                                    .map(|e| e.step.clone())
                                    .collect();
                                let disabled: Vec<String> = w
                                    .priority_chain
                                    .entries
                                    .iter()
                                    .filter(|e| e.state == TaskState::Disabled)
                                    .map(|e| e.step.clone())
                                    .collect();
                                let mut chain = build_priority_chain(&w.capabilities);
                                if !order.is_empty() {
                                    chain.reorder(&order);
                                }
                                for entry in &mut chain.entries {
                                    if disabled.iter().any(|s| s == &entry.step) {
                                        entry.state = TaskState::Disabled;
                                    }
                                }
                                w.priority_chain = chain;
                                Some(w.clone())
                            })
                        };
                        if let Some(updated) = updated {
                            let _ = events.send(ControlEvent::WorkerUpdated(updated));
                        }
                    }
                    Message::Done { job, done, .. } => {
                        let mut carried = Vec::new();
                        let mut failed = None;
                        loop {
                            match wire::read_frame(&mut link) {
                                Ok(Frame::End) => break,
                                Ok(Frame::Blob(entry)) => {
                                    let mut bytes = Vec::new();
                                    let read = {
                                        let mut blob = wire::blob_bytes(&mut link, &entry);
                                        blob.read_to_end(&mut bytes)
                                    };
                                    if let Err(e) = read {
                                        failed = Some(e.to_string());
                                        break;
                                    }
                                    carried.push((entry, bytes));
                                }
                                Ok(other) => {
                                    failed = Some(format!("unexpected frame {other:?}"));
                                    break;
                                }
                                Err(e) => {
                                    failed = Some(e.to_string());
                                    break;
                                }
                            }
                        }
                        if let Some(why) = failed {
                            gone_why = why;
                            break;
                        }
                        forward_event(
                            &active_tx,
                            BridgeWorkerEvent::Result {
                                worker_id: wid.clone(),
                                job,
                                result: Ok((done, carried)),
                            },
                        );
                    }
                    Message::Error { job, why, .. } => {
                        forward_event(
                            &active_tx,
                            BridgeWorkerEvent::Result {
                                worker_id: wid.clone(),
                                job,
                                result: Err(why),
                            },
                        );
                    }
                    Message::EngineInstallResult {
                        engine,
                        ok,
                        message,
                    } => {
                        let detail = message.unwrap_or_default();
                        let level = if ok {
                            LogLevel::Info
                        } else {
                            LogLevel::Error
                        };
                        emit_log_level(
                            &log_bus,
                            &events,
                            &conductor_id,
                            Some(&wid),
                            Some(&name),
                            level,
                            if ok {
                                "worker.engine.install.ok"
                            } else {
                                "worker.engine.install.fail"
                            },
                            format!(
                                "@{name}: engine {engine} install {}: {detail}",
                                if ok { "succeeded" } else { "failed" }
                            ),
                        );
                    }
                    Message::Bye { why } => {
                        gone_why = format!("bye: {why}");
                        break;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    let link_ours = links
        .read()
        .ok()
        .is_some_and(|map| map.get(&wid).is_some_and(|link| link.conn_id == conn_id));
    let peer_ours = peers
        .read()
        .ok()
        .is_some_and(|map| map.get(&wid).is_some_and(|peer| peer.conn_id == conn_id));
    if !link_ours && !peer_ours {
        return;
    }
    forward_event(
        &active_tx,
        BridgeWorkerEvent::Gone {
            worker_id: wid.clone(),
            why: gone_why.clone(),
        },
    );
    if link_ours {
        if let Ok(mut map) = links.write() {
            map.remove(&wid);
        }
    }
    if peer_ours {
        if let Ok(mut map) = peers.write() {
            map.remove(&wid);
        }
    }
    if let Ok(mut map) = workers.write() {
        map.remove(&wid);
    }
    let _ = events.send(ControlEvent::WorkerLeft {
        worker_id: wid.clone(),
    });
    emit_log(
        &log_bus,
        &events,
        &conductor_id,
        Some(&wid),
        Some(&name),
        "worker.leave",
        format!("@{name} disconnected ({gone_why})"),
    );
}

pub(super) fn build_priority_chain(capabilities: &[String]) -> PriorityChain {
    let has = |needle: &str| {
        capabilities
            .iter()
            .any(|c| c == needle || c.starts_with(needle))
    };
    let steps: &[(&str, Option<(&str, &str)>)] = &[
        ("merge.mix", None),
        ("render.sound", None),
        ("render.speak", Some(("tts:", "No TTS engine"))),
        ("render.lines", None),
        ("digest", None),
        ("crawl", None),
    ];
    let entries = steps
        .iter()
        .map(|(step, req)| {
            let state = match req {
                Some((cap, reason)) if !has(cap) => TaskState::Unavailable {
                    reason: (*reason).to_owned(),
                },
                _ => TaskState::Active,
            };
            TaskPriorityEntry {
                step: (*step).to_owned(),
                state,
            }
        })
        .collect();
    PriorityChain { entries }
}

fn send_raw(tx: &Sender<Vec<u8>>, msg: &Message) -> Result<()> {
    let mut buf = Vec::new();
    protocol::send(&mut buf, msg)?;
    tx.send(buf)
        .map_err(|_| anyhow::anyhow!("outbound TLS channel closed"))
}

fn emit_log(
    log_bus: &LogBus,
    events: &broadcast::Sender<ControlEvent>,
    conductor_id: &str,
    worker_id: Option<&str>,
    worker_alias: Option<&str>,
    kind: &str,
    message: String,
) {
    emit_log_level(
        log_bus,
        events,
        conductor_id,
        worker_id,
        worker_alias,
        LogLevel::Info,
        kind,
        message,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_log_level(
    log_bus: &LogBus,
    events: &broadcast::Sender<ControlEvent>,
    conductor_id: &str,
    worker_id: Option<&str>,
    worker_alias: Option<&str>,
    level: LogLevel,
    kind: &str,
    message: String,
) {
    let rec = log_bus.emit(LogRecord {
        seq: 0,
        ts: String::new(),
        level,
        source: LogSource::Conductor,
        worker_id: worker_id.map(str::to_owned),
        worker_alias: worker_alias.map(str::to_owned),
        conductor_id: Some(conductor_id.to_owned()),
        chapter: None,
        step: None,
        unit: None,
        kind: kind.to_owned(),
        message,
        meta: Value::Null,
    });
    let _ = events.send(ControlEvent::Log(rec));
}
