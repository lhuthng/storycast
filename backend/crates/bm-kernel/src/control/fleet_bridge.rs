//! Real `wire.rs` TLS fleet listener hosted by `ConductorServer`, accepting
//! local and remote `bm worker` connections and pushing live control messages.

use anyhow::{Context, Result};
use bm_protocol::{ControlEvent, WorkerSummary};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;
use tokio::sync::broadcast;

use crate::fleet::BridgeWorkerEvent;
use crate::join::JoinToken;
use crate::logbus::LogBus;
use crate::protocol::{self, Message};
use crate::tier::Tier;

mod peer;

/// Public connection info returned by `GET /join`.
#[derive(Debug, Clone, Serialize)]
pub struct JoinInfo {
    pub fleet_addr: String,
    pub local_addr: String,
    pub tls_pin: String,
    pub join_token: String,
    pub command: String,
}

pub(super) struct LivePeer {
    pub conn_id: u64,
    pub alias: String,
    pub runtimes: Vec<String>,
    pub max_jobs: Option<u16>,
    pub prefer: Vec<Tier>,
    pub priority_chain: Vec<String>,
    pub disabled_steps: Vec<String>,
    pub outbound: Sender<Vec<u8>>,
}

#[derive(Clone)]
pub(super) struct LiveLink {
    pub conn_id: u64,
    pub tx: Sender<Vec<u8>>,
}

/// Live TLS fleet bridge owned by `ConductorState`.
pub(super) struct FleetBridge {
    fleet_addr: String,
    local_addr: String,
    tls_pin: String,
    join_token: String,
    local_token: String,
    links: Arc<RwLock<BTreeMap<String, LiveLink>>>,
    peers: Arc<RwLock<BTreeMap<String, LivePeer>>>,
    disconnected: Arc<RwLock<BTreeSet<String>>>,
    active_tx: Arc<RwLock<Option<Sender<BridgeWorkerEvent>>>>,
    stop: Arc<AtomicBool>,
}

impl FleetBridge {
    pub(super) fn start(
        conductor_id: String,
        join_secret: String,
        workers: Arc<RwLock<BTreeMap<String, WorkerSummary>>>,
        events: broadcast::Sender<ControlEvent>,
        log_bus: LogBus,
    ) -> Result<Arc<Self>> {
        let identity = crate::tls::Identity::generate()?;
        let tls_cfg = crate::tls::server_config(&identity)?;
        let listener = TcpListener::bind("0.0.0.0:0").context("binding fleet TLS listener")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let lan_ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_owned());
        let fleet_addr = format!("{lan_ip}:{port}");
        let local_addr = format!("127.0.0.1:{port}");
        let tls_pin = identity.fingerprint;
        let tag = crate::build_info::release_tag().unwrap_or_default();

        let join_token =
            JoinToken::new(&fleet_addr, &join_secret, &tls_pin, &tag, crate::build_info::REPO)
                .encode();
        let local_token =
            JoinToken::new(&local_addr, &join_secret, &tls_pin, &tag, crate::build_info::REPO)
                .encode();

        let links: Arc<RwLock<BTreeMap<String, LiveLink>>> =
            Arc::new(RwLock::new(BTreeMap::new()));
        let peers: Arc<RwLock<BTreeMap<String, LivePeer>>> =
            Arc::new(RwLock::new(BTreeMap::new()));
        let disconnected: Arc<RwLock<BTreeSet<String>>> =
            Arc::new(RwLock::new(BTreeSet::new()));
        let active_tx: Arc<RwLock<Option<Sender<BridgeWorkerEvent>>>> =
            Arc::new(RwLock::new(None));
        let next_conn = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let bridge = Arc::new(Self {
            fleet_addr,
            local_addr,
            tls_pin,
            join_token,
            local_token,
            links: Arc::clone(&links),
            peers: Arc::clone(&peers),
            disconnected: Arc::clone(&disconnected),
            active_tx: Arc::clone(&active_tx),
            stop: Arc::clone(&stop),
        });

        let stop_flag = Arc::clone(&stop);
        thread::Builder::new()
            .name("conductor-fleet-accept".to_owned())
            .spawn(move || {
                while !stop_flag.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nodelay(true);
                            let _ = stream.set_nonblocking(false);
                            let tls_cfg = Arc::clone(&tls_cfg);
                            let secret = join_secret.clone();
                            let cond_id = conductor_id.clone();
                            let workers = Arc::clone(&workers);
                            let links = Arc::clone(&links);
                            let peers = Arc::clone(&peers);
                            let disconnected = Arc::clone(&disconnected);
                            let active_tx = Arc::clone(&active_tx);
                            let next_conn = Arc::clone(&next_conn);
                            let events = events.clone();
                            let log_bus = log_bus.clone();
                            let _ = thread::Builder::new()
                                .name("conductor-fleet-peer".to_owned())
                                .spawn(move || {
                                    peer::serve_peer(
                                        stream, tls_cfg, secret, cond_id, workers, links, peers,
                                        disconnected, active_tx, next_conn, events, log_bus,
                                    );
                                });
                        }
                        Err(_) => thread::sleep(Duration::from_millis(40)),
                    }
                }
            })
            .context("spawning fleet accept thread")?;

        Ok(bridge)
    }

    /// Snapshots all currently connected (non-disconnected) workers and attaches
    /// a live event channel so `fleet::go_with_bridge` drives jobs over existing TLS links.
    pub(super) fn attach_run(
        &self,
    ) -> (Vec<BridgeWorkerEvent>, mpsc::Receiver<BridgeWorkerEvent>) {
        let (tx, rx) = mpsc::channel();
        if let Ok(mut slot) = self.active_tx.write() {
            *slot = Some(tx);
        }
        let disc = self
            .disconnected
            .read()
            .map(|s| s.clone())
            .unwrap_or_default();
        let initial = self
            .peers
            .read()
            .map(|map| {
                map.iter()
                    .filter(|(wid, _)| !disc.contains(*wid))
                    .map(|(wid, p)| BridgeWorkerEvent::Joined {
                        worker_id: wid.clone(),
                        alias: p.alias.clone(),
                        runtimes: p.runtimes.clone(),
                        max_jobs: p.max_jobs,
                        prefer: p.prefer.clone(),
                        priority_chain: p.priority_chain.clone(),
                        disabled_steps: p.disabled_steps.clone(),
                        outbound: p.outbound.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        (initial, rx)
    }

    pub(super) fn detach_run(&self) {
        if let Ok(mut slot) = self.active_tx.write() {
            *slot = None;
        }
    }

    pub(super) fn join_info(&self) -> JoinInfo {
        JoinInfo {
            fleet_addr: self.fleet_addr.clone(),
            local_addr: self.local_addr.clone(),
            tls_pin: self.tls_pin.clone(),
            join_token: self.join_token.clone(),
            command: format!("bm worker join {}", self.join_token),
        }
    }

    pub(super) fn decoded_join_token(&self) -> Result<JoinToken> {
        JoinToken::decode(&self.join_token)
    }

    pub(super) fn local_token(&self) -> &str {
        &self.local_token
    }

    /// Sends a protocol message to a connected worker over its live TLS stream.
    pub(super) fn send_to(&self, worker_id: &str, msg: &Message) -> bool {
        let mut buf = Vec::new();
        if protocol::send(&mut buf, msg).is_err() {
            return false;
        }
        let sender = self
            .links
            .read()
            .ok()
            .and_then(|map| map.get(worker_id).map(|link| link.tx.clone()));
        sender.is_some_and(|tx| tx.send(buf).is_ok())
    }

    pub(super) fn update_peer_policy(
        &self,
        worker_id: &str,
        priority_chain: Option<Vec<String>>,
        disabled_steps: Option<Vec<String>>,
        max_jobs: Option<u16>,
    ) {
        if let Ok(mut map) = self.peers.write() {
            if let Some(p) = map.get_mut(worker_id) {
                if let Some(ref order) = priority_chain {
                    p.priority_chain = order.clone();
                }
                if let Some(ref disabled) = disabled_steps {
                    p.disabled_steps = disabled.clone();
                }
                if let Some(mj) = max_jobs {
                    p.max_jobs = Some(mj);
                }
            }
        }
        forward_event(
            &self.active_tx,
            BridgeWorkerEvent::Policy {
                worker_id: worker_id.to_owned(),
                priority_chain,
                disabled_steps,
                max_jobs,
                draining: None,
            },
        );
    }

    pub(super) fn set_peer_draining(&self, worker_id: &str, draining: bool) {
        forward_event(
            &self.active_tx,
            BridgeWorkerEvent::Policy {
                worker_id: worker_id.to_owned(),
                priority_chain: None,
                disabled_steps: None,
                max_jobs: None,
                draining: Some(draining),
            },
        );
    }

    /// Unlinks a live worker from the fleet (standby/disconnected state:
    /// stays reachable, receives zero jobs, never auto-rejoins until `connect_worker`).
    pub(super) fn unlink_worker(&self, worker_id: &str) -> bool {
        if let Ok(mut set) = self.disconnected.write() {
            set.insert(worker_id.to_owned());
        }
        forward_event(
            &self.active_tx,
            BridgeWorkerEvent::Gone {
                worker_id: worker_id.to_owned(),
                why: "disconnected by user".to_owned(),
            },
        );
        self.peers
            .read()
            .is_ok_and(|map| map.contains_key(worker_id))
    }

    /// Re-links a standby/disconnected worker back into the active fleet.
    pub(super) fn connect_worker(&self, worker_id: &str) -> bool {
        if let Ok(mut set) = self.disconnected.write() {
            set.remove(worker_id);
        }
        let peer = self
            .peers
            .read()
            .ok()
            .and_then(|map| {
                let p = map.get(worker_id)?;
                Some(BridgeWorkerEvent::Joined {
                    worker_id: worker_id.to_owned(),
                    alias: p.alias.clone(),
                    runtimes: p.runtimes.clone(),
                    max_jobs: p.max_jobs,
                    prefer: p.prefer.clone(),
                    priority_chain: p.priority_chain.clone(),
                    disabled_steps: p.disabled_steps.clone(),
                    outbound: p.outbound.clone(),
                })
            });
        if let Some(ev) = peer {
            forward_event(&self.active_tx, ev);
            return true;
        }
        false
    }

    /// Sends `Bye` (with `"shutdown: ..."` so the worker process exits cleanly)
    /// and closes the outbound channel for `worker_id`.
    pub(super) fn disconnect_worker(&self, worker_id: &str, shutdown: bool) -> bool {
        if shutdown {
            if let Ok(mut set) = self.disconnected.write() {
                set.remove(worker_id);
            }
        }
        let why = if shutdown {
            "shutdown: requested by user".to_owned()
        } else {
            "disconnected by user".to_owned()
        };
        let mut bye = Vec::new();
        if protocol::send(&mut bye, &Message::Bye { why }).is_err() {
            return false;
        }
        let sender = self
            .links
            .write()
            .ok()
            .and_then(|mut map| map.remove(worker_id).map(|link| link.tx));
        if let Some(tx) = sender {
            let _ = tx.send(bye);
            drop(tx);
            return true;
        }
        false
    }

    pub(super) fn shutdown(&self) {
        self.shutdown_with_workers(false);
    }

    pub(super) fn shutdown_with_workers(&self, shutdown_workers: bool) {
        self.stop.store(true, Ordering::SeqCst);
        let why = if shutdown_workers {
            "shutdown: conductor shutting down".to_owned()
        } else {
            "conductor shutting down".to_owned()
        };
        let mut bye = Vec::new();
        let _ = protocol::send(&mut bye, &Message::Bye { why });
        if let Ok(mut map) = self.links.write() {
            for (_, link) in std::mem::take(&mut *map) {
                let _ = link.tx.send(bye.clone());
            }
        }
    }
}

fn detect_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip.to_string()),
        _ => None,
    }
}

fn forward_event(active_tx: &Arc<RwLock<Option<Sender<BridgeWorkerEvent>>>>, ev: BridgeWorkerEvent) {
    if let Ok(guard) = active_tx.read() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(ev);
        }
    }
}

