//! The worker: it joins a conductor, receives offers, syncs what each job
//! needs, runs accepted jobs concurrently on worker threads, and sends results
//! back over the shared pinned TLS connection.

use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::cache::Cache;
use crate::job::{self, Packet};
use crate::protocol::{self, Message, INTERFACE};
use crate::runner::Outcome;
use crate::tier::Tier;
use crate::wire::{self, Entry, Frame};

const EVICT_EVERY_JOBS: usize = 32;
const EVICT_SYNC_BYTES: u64 = 64 * 1024 * 1024;

/// How a worker's connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The conductor would not have it.
    Refused(String),
    /// The conductor wants this tag before the worker can join.
    Update { tag: String, repo: String, why: String },
    /// The conductor said goodbye.
    Bye(String),
    /// The connection closed or broke; the text says how.
    Lost(String),
}

/// One worker: where it joins, who it is, and where it keeps blobs.
#[derive(Debug)]
pub struct Worker {
    at: String,
    name: String,
    secret: String,
    cache: Cache,
    runtimes: Vec<String>,
    /// How often it says it is alive while a job runs.
    heartbeat: Duration,
    /// The cache cap in bytes when a job's settings name none; `None` is no cap.
    cache_cap: Option<u64>,
    /// The SHA-256 hex fingerprint of the conductor's TLS certificate.
    tls_pin: String,
    /// Preferred job tiers in priority order.
    prefer: Vec<Tier>,
    /// Optional cap on concurrent jobs advertised to the conductor.
    max_jobs: Option<u16>,
    /// Capabilities beyond `runtimes`, such as `tts:<engine>`.
    capabilities: Vec<String>,
    /// Capabilities the operator turned off.
    disabled: Vec<String>,
    /// Apply a conductor's update request by re-exec instead of refusing.
    auto_update: bool,
    /// The worker's local `origins` folder, for linking local engine models.
    origins: Option<std::path::PathBuf>,
    /// Stable immutable worker identifier.
    worker_id: String,
    /// Ordered step priority chain advertised to the conductor.
    priority_chain: Vec<String>,
    /// Steps explicitly disabled by policy.
    disabled_steps: Vec<String>,
    /// Health-based auto-off policy.
    auto_off: bm_protocol::AutoOffPolicy,
}

enum Flow {
    Continue,
    End(Ended),
}

impl Worker {
    /// A worker named `name` that joins `at` (host and port) with `secret`.
    /// Every worker runs the kernel's op steps; `runtimes` names what else it can run.
    pub fn new(at: &str, name: &str, secret: &str, cache: Cache, runtimes: Vec<String>) -> Worker {
        Worker {
            at: at.to_owned(),
            name: name.to_owned(),
            secret: secret.to_owned(),
            cache,
            runtimes,
            heartbeat: Duration::from_secs(10),
            cache_cap: None,
            tls_pin: String::new(),
            prefer: Vec::new(),
            max_jobs: None,
            capabilities: Vec::new(),
            disabled: Vec::new(),
            auto_update: true,
            origins: None,
            worker_id: String::new(),
            priority_chain: Vec::new(),
            disabled_steps: Vec::new(),
            auto_off: bm_protocol::AutoOffPolicy::default(),
        }
    }

    /// Sets the stable immutable `worker_id`.
    pub fn worker_id(mut self, id: impl Into<String>) -> Worker {
        self.worker_id = id.into();
        self
    }

    /// Sets the ordered per-step priority chain (`A > B > C`).
    pub fn priority_chain(mut self, chain: Vec<String>) -> Worker {
        self.priority_chain = chain;
        self
    }

    /// Disables specific pipeline steps on this worker.
    pub fn disable_steps(mut self, steps: Vec<String>) -> Worker {
        self.disabled_steps = steps;
        self
    }

    /// Configures health-based auto-off behavior.
    pub fn auto_off(mut self, policy: bm_protocol::AutoOffPolicy) -> Worker {
        self.auto_off = policy;
        self
    }

    /// Uses `origins` for local engine model weights on this worker.
    pub fn origins(mut self, origins: std::path::PathBuf) -> Worker {
        self.origins = Some(origins);
        self
    }

    /// Advertises capabilities beyond the runtime flags.
    pub fn capabilities(mut self, capabilities: Vec<String>) -> Worker {
        self.capabilities = capabilities;
        self
    }

    /// Leaves these capabilities out of the hello.
    pub fn disable(mut self, disabled: Vec<String>) -> Worker {
        self.disabled = disabled;
        self
    }

    /// Whether an update request is applied or reported as a refusal.
    pub fn auto_update(mut self, auto_update: bool) -> Worker {
        self.auto_update = auto_update;
        self
    }

    /// Advertises preferred job tiers in priority order.
    pub fn prefer(mut self, prefer: Vec<Tier>) -> Worker {
        self.prefer = prefer;
        self
    }

    /// Advertises an optional cap on concurrent jobs.
    pub fn max_jobs(mut self, max_jobs: Option<u16>) -> Worker {
        self.max_jobs = max_jobs;
        self
    }

    /// Pins the conductor's TLS certificate by its 64-hex SHA-256 fingerprint.
    pub fn pin(mut self, pin: &str) -> Worker {
        self.tls_pin = pin.trim().to_owned();
        self
    }

    /// Says it is alive every `every`, unless the conductor asks for less often.
    pub fn heartbeat(mut self, every: Duration) -> Worker {
        self.heartbeat = every;
        self
    }

    /// Evicts the cache to `bytes` after each job when the job's settings name no size.
    pub fn cache_cap(mut self, bytes: Option<u64>) -> Worker {
        self.cache_cap = bytes;
        self
    }

    /// Joins and serves until the connection ends. What happens is written to `log`.
    pub fn serve(&self, log: &mut impl Write) -> Result<Ended> {
        let tcp = match TcpStream::connect(&self.at) {
            Ok(stream) => stream,
            Err(e) => return Ok(Ended::Lost(e.to_string())),
        };
        if let Err(e) = tcp.set_nodelay(true) {
            return Ok(Ended::Lost(e.to_string()));
        }
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
        let mut link = match crate::tls::ClientLink::connect(tcp, &self.tls_pin, out_rx) {
            Ok(link) => link,
            Err(e) => return Ok(Ended::Lost(format!("{e:#}"))),
        };
        let mut runtimes = self.runtimes.clone();
        let off = |name: &str| self.disabled.iter().any(|cap| cap == name);
        for (bin, flag) in [("ffmpeg", "-version"), ("sox", "--version")] {
            if !off(bin) && !runtimes.iter().any(|r| r == bin) && crate::mix::probe_tool(bin, flag) {
                runtimes.push(bin.to_owned());
            }
        }
        let capabilities: Vec<String> = self
            .capabilities
            .iter()
            .filter(|cap| !self.disabled.iter().any(|name| name == *cap))
            .cloned()
            .collect();
        let hello = Message::Hello {
            name: self.name.clone(),
            secret: self.secret.clone(),
            interface: INTERFACE,
            runtimes,
            prefer: self.prefer.clone(),
            max_jobs: self.max_jobs,
            version: crate::build_info::VERSION.to_owned(),
            git_sha: crate::build_info::GIT_SHA.to_owned(),
            target: crate::build_info::TARGET.to_owned(),
            release_tag: crate::build_info::RELEASE_TAG.map(str::to_owned),
            capabilities,
            worker_id: self.worker_id.clone(),
            priority_chain: self.priority_chain.clone(),
            disabled_steps: self.disabled_steps.clone(),
        };
        if let Err(e) = send_msg(&out_tx, &hello) {
            return Ok(Ended::Lost(e.to_string()));
        }
        let mut heartbeat = self.heartbeat;
        match protocol::receive(&mut link) {
            Ok(Message::Welcome { heartbeat_ms, .. }) => {
                heartbeat = heartbeat.min(Duration::from_millis(heartbeat_ms));
            }
            Ok(Message::Refused { why }) => return Ok(Ended::Refused(why)),
            Ok(Message::Update { tag, repo, why }) if self.auto_update => {
                return Ok(Ended::Update { tag, repo, why });
            }
            Ok(Message::Update { why, .. }) => {
                return Ok(Ended::Refused(format!("the conductor wants an update: {why}")));
            }
            Ok(other) => return Ok(Ended::Lost(format!("expected a welcome, got {other:?}"))),
            Err(e) => return Ok(Ended::Lost(e.to_string())),
        }
        writeln!(log, "joined as {} at {}", self.name, self.at)?;
        log.flush()?;
        let log_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let active_cancels: Arc<Mutex<BTreeMap<u64, Arc<AtomicBool>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let active_jobs = Arc::new(AtomicUsize::new(0));
        let jobs_since_evict = Arc::new(AtomicUsize::new(0));
        let synced_since_evict = Arc::new(AtomicU64::new(0));
        let (stop_hb_tx, stop_hb_rx) = mpsc::channel::<()>();
        {
            let tx = out_tx.clone();
            let active = Arc::clone(&active_jobs);
            let every = heartbeat.max(Duration::from_millis(10));
            thread::spawn(move || loop {
                match stop_hb_rx.recv_timeout(every) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if active.load(Ordering::SeqCst) == 0
                            && send_msg(&tx, &Message::Beat { job: None }).is_err()
                        {
                            break;
                        }
                    }
                }
            });
        }
        let mut jobs: Vec<thread::JoinHandle<()>> = Vec::new();
        let ended = loop {
            flush_logs(&log_lines, log)?;
            let frame = match wire::read_frame(&mut link) {
                Ok(frame) => frame,
                Err(e) => break Ended::Lost(e.to_string()),
            };
            flush_logs(&log_lines, log)?;
            let message = match frame {
                Frame::Message(value) => match serde_json::from_value::<Message>(value) {
                    Ok(message) => message,
                    Err(e) => break Ended::Lost(e.to_string()),
                },
                other => {
                    break Ended::Lost(format!("expected an offer, got {other:?}"));
                }
            };
            match message {
                Message::Offer {
                    job,
                    workspace,
                    unit,
                    step,
                    key,
                    events,
                    route_health,
                } => {
                    let flow = (|| -> Result<Flow> {
                        let entries = match wire::read_frame(&mut link)? {
                            Frame::Need(entries) => entries,
                            frame => {
                                return Ok(Flow::End(Ended::Lost(format!(
                                    "expected a need, got {frame:?}"
                                ))))
                            }
                        };
                        let packet = Packet {
                            workspace,
                            unit,
                            step,
                            key,
                            events,
                            entries,
                            route_health,
                        };
                        let mut wanted = Vec::new();
                        let mut wanted_hashes = BTreeSet::new();
                        for entry in &packet.entries {
                            if !self.cache.holds(entry.kind, &entry.hash)?
                                && wanted_hashes.insert(entry.hash)
                            {
                                wanted.push(entry.id.clone());
                            }
                        }
                        let mut synced = 0u64;
                        if wanted.is_empty() {
                            send_msg(&out_tx, &Message::Accepted)?;
                        } else {
                            let mut buf = Vec::new();
                            wire::write_want(&mut buf, &wanted)?;
                            send_raw(&out_tx, buf)?;
                            loop {
                                match wire::read_frame(&mut link)? {
                                    Frame::End => break,
                                    Frame::Blob(entry) => {
                                        let mut bytes = wire::blob_bytes(&mut link, &entry);
                                        self.cache.take(
                                            entry.kind,
                                            &entry.hash,
                                            entry.size,
                                            &mut bytes,
                                        )?;
                                        synced += entry.size;
                                    }
                                    frame => {
                                        return Ok(Flow::End(Ended::Lost(format!(
                                            "expected a blob or an end, got {frame:?}"
                                        ))))
                                    }
                                }
                            }
                        }
                        if synced > 0 {
                            synced_since_evict.fetch_add(synced, Ordering::Relaxed);
                            writeln!(log, "job {job}: synced {synced} bytes")?;
                        } else {
                            writeln!(log, "job {job}: nothing to sync")?;
                        }
                        log.flush()?;

                        let cache = self.cache.clone();
                        let tx = out_tx.clone();
                        let cap = self.cache_cap_for(&packet);
                        let logs = Arc::clone(&log_lines);
                        let worker_origins = self.origins.clone();
                        let evict_jobs = Arc::clone(&jobs_since_evict);
                        let evict_bytes = Arc::clone(&synced_since_evict);
                        let cancel_flag = Arc::new(AtomicBool::new(false));
                        if let Ok(mut map) = active_cancels.lock() {
                            map.insert(job, Arc::clone(&cancel_flag));
                        }
                        let cancels_ref = Arc::clone(&active_cancels);
                        active_jobs.fetch_add(1, Ordering::SeqCst);
                        let active = Arc::clone(&active_jobs);
                        let handle = thread::spawn(move || {
                            struct ActiveGuard(Arc<AtomicUsize>);
                            impl Drop for ActiveGuard {
                                fn drop(&mut self) {
                                    self.0.fetch_sub(1, Ordering::SeqCst);
                                }
                            }
                            let _active = ActiveGuard(active);
                            let outcome = thread::scope(|scope| {
                                let exec = scope.spawn(|| {
                                    job::execute_with_origins(
                                        &packet,
                                        &cache,
                                        worker_origins.as_deref(),
                                    )
                                });
                                let mut next = Instant::now() + heartbeat;
                                while !exec.is_finished() {
                                    if cancel_flag.load(Ordering::SeqCst) {
                                        break;
                                    }
                                    let now = Instant::now();
                                    if now >= next {
                                        if send_msg(&tx, &Message::Beat { job: Some(job) }).is_err()
                                        {
                                            break;
                                        }
                                        next = now + heartbeat;
                                    } else {
                                        thread::sleep((next - now).min(Duration::from_millis(20)));
                                    }
                                }
                                exec.join()
                            });
                            if let Ok(mut map) = cancels_ref.lock() {
                                map.remove(&job);
                            }
                            if cancel_flag.load(Ordering::SeqCst) {
                                note_log(&logs, format!("job {job} cancelled"));
                                return;
                            }
                            let (done, carried) = match outcome {
                                Ok(Ok(found)) => found,
                                Ok(Err(why)) => {
                                    let why = format!("{why:#}");
                                    let _ = send_msg(
                                        &tx,
                                        &Message::Error {
                                            job,
                                            why: why.clone(),
                                        },
                                    );
                                    note_log(&logs, format!("job {job} broke: {why}"));
                                    return;
                                }
                                Err(_) => {
                                    let why = "the job panicked".to_owned();
                                    let _ = send_msg(
                                        &tx,
                                        &Message::Error {
                                            job,
                                            why: why.clone(),
                                        },
                                    );
                                    note_log(&logs, format!("job {job} broke: {why}"));
                                    return;
                                }
                            };
                            if cap != u64::MAX {
                                let done_count = evict_jobs.fetch_add(1, Ordering::Relaxed) + 1;
                                let synced_bytes = evict_bytes.load(Ordering::Relaxed);
                                if synced_bytes >= cap
                                    || done_count >= EVICT_EVERY_JOBS
                                    || synced_bytes >= EVICT_SYNC_BYTES
                                {
                                    evict_jobs.store(0, Ordering::Relaxed);
                                    evict_bytes.store(0, Ordering::Relaxed);
                                    let _ = cache.evict_under(cap, &[]);
                                }
                            }
                            let blobs: Vec<Entry> =
                                carried.iter().map(|(entry, _)| entry.clone()).collect();
                            let mut buf = Vec::new();
                            let built = protocol::send(
                                &mut buf,
                                &Message::Done {
                                    job,
                                    done: done.clone(),
                                    blobs,
                                },
                            )
                            .and_then(|()| {
                                for (entry, bytes) in &carried {
                                    wire::write_blob(&mut buf, entry)?;
                                    buf.extend_from_slice(bytes);
                                }
                                wire::write_end(&mut buf)
                            });
                            if built.is_ok() {
                                let _ = send_raw(&tx, buf);
                            }
                            note_log(
                                &logs,
                                format!(
                                    "job {job} {} on {}: {}",
                                    packet.step,
                                    packet.unit,
                                    how(&done.outcome)
                                ),
                            );
                        });
                        jobs.retain(|h| !h.is_finished());
                        jobs.push(handle);
                        Ok(Flow::Continue)
                    })();
                    match flow {
                        Ok(Flow::Continue) => {}
                        Ok(Flow::End(ended)) => break ended,
                        Err(e) => break Ended::Lost(e.to_string()),
                    }
                }
                Message::Cancel { job, why } => {
                    if let Ok(map) = active_cancels.lock() {
                        if let Some(flag) = map.get(&job) {
                            flag.store(true, Ordering::SeqCst);
                        }
                    }
                    let _ = send_msg(&out_tx, &Message::Cancelled { job });
                    note_log(&log_lines, format!("job {job}: cancel requested ({why})"));
                }
                Message::RecheckCapabilities => {
                    let _ = send_msg(
                        &out_tx,
                        &current_capabilities(
                            &self.runtimes,
                            &self.capabilities,
                            self.origins.as_deref(),
                            &self.disabled,
                        ),
                    );
                }
                Message::InstallEngine {
                    engine,
                    release_tag,
                    needs_bm_tts,
                    source,
                } => {
                    let tx = out_tx.clone();
                    let runtimes = self.runtimes.clone();
                    let capabilities = self.capabilities.clone();
                    let configured_origins = self.origins.clone();
                    let disabled = self.disabled.clone();
                    let logs = Arc::clone(&log_lines);
                    thread::spawn(move || {
                        let root = configured_origins
                            .as_deref()
                            .and_then(std::path::Path::parent)
                            .map(std::path::Path::to_path_buf)
                            .unwrap_or_else(|| {
                                std::env::current_dir()
                                    .unwrap_or_else(|_| std::path::PathBuf::from("."))
                            });
                        let origins = configured_origins
                            .clone()
                            .unwrap_or_else(|| root.join("origins"));
                        let result = crate::setup::install_engine_with_source(
                            &root,
                            &origins,
                            &engine,
                            release_tag.as_deref(),
                            needs_bm_tts,
                            source.as_ref(),
                        );
                        let (ok, message) = match result {
                            Ok(summary) => (true, summary),
                            Err(error) => (false, format!("{error:#}")),
                        };
                        note_log(
                            &logs,
                            format!(
                                "engine {engine} install {}: {message}",
                                if ok { "succeeded" } else { "failed" }
                            ),
                        );
                        let _ = send_msg(
                            &tx,
                            &Message::EngineInstallResult {
                                engine,
                                ok,
                                message: Some(message),
                            },
                        );
                        let _ = send_msg(
                            &tx,
                            &current_capabilities(
                                &runtimes,
                                &capabilities,
                                configured_origins.as_deref(),
                                &disabled,
                            ),
                        );
                    });
                }
                Message::SetWorkerPolicy { .. } => {
                    note_log(&log_lines, "worker policy updated by conductor".to_owned());
                }
                Message::Bye { why } => break Ended::Bye(why),
                other => break Ended::Lost(format!("expected an offer, got {other:?}")),
            }
        };
        drop(stop_hb_tx);
        let immediate_shutdown =
            matches!(&ended, Ended::Bye(why) if why.starts_with("shutdown:"));
        if !immediate_shutdown {
            for handle in jobs {
                let _ = handle.join();
            }
        }
        flush_logs(&log_lines, log)?;
        Ok(ended)
    }

    fn cache_cap_for(&self, packet: &Packet) -> u64 {
        let configured = packet
            .entries
            .iter()
            .find(|entry| entry.id == "settings")
            .and_then(|entry| self.cache.store().get(entry.kind, &entry.hash).ok())
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|settings| {
                settings
                    .get("storage")
                    .and_then(|storage| storage.get("worker_cache_gb"))
                    .cloned()
            });
        match configured.and_then(|value| value.as_f64()) {
            Some(gb) => (gb * 1024.0 * 1024.0 * 1024.0) as u64,
            None => self.cache_cap.unwrap_or(u64::MAX),
        }
    }
}

fn current_capabilities(
    runtimes: &[String],
    capabilities: &[String],
    origins: Option<&std::path::Path>,
    disabled: &[String],
) -> Message {
    let mut probed_runtimes = runtimes.to_vec();
    let off = |name: &str| disabled.iter().any(|cap| cap == name);
    for (bin, flag) in [("ffmpeg", "-version"), ("sox", "--version")] {
        if !off(bin)
            && !probed_runtimes.iter().any(|r| r == bin)
            && crate::mix::probe_tool(bin, flag)
        {
            probed_runtimes.push(bin.to_owned());
        }
    }
    let probed_caps = match origins {
        Some(origins) => crate::capability::detect(origins, disabled),
        None => capabilities
            .iter()
            .filter(|cap| !disabled.iter().any(|d| d == *cap))
            .cloned()
            .collect(),
    };
    Message::Capabilities {
        runtimes: probed_runtimes,
        capabilities: probed_caps,
    }
}

fn send_raw(tx: &mpsc::Sender<Vec<u8>>, bytes: Vec<u8>) -> std::io::Result<()> {
    tx.send(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "connection closed"))
}

fn send_msg(tx: &mpsc::Sender<Vec<u8>>, message: &Message) -> std::io::Result<()> {
    let mut buf = Vec::new();
    protocol::send(&mut buf, message)?;
    send_raw(tx, buf)
}

fn note_log(logs: &Arc<Mutex<Vec<String>>>, line: String) {
    if let Ok(mut guard) = logs.lock() {
        guard.push(line);
    }
}

fn flush_logs(logs: &Arc<Mutex<Vec<String>>>, out: &mut impl Write) -> Result<()> {
    let lines: Vec<String> = match logs.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(_) => Vec::new(),
    };
    if lines.is_empty() {
        return Ok(());
    }
    for line in lines {
        writeln!(out, "{line}")?;
    }
    out.flush()?;
    Ok(())
}

fn how(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Next => "next".to_owned(),
        Outcome::Fail(failure) => format!("failed {}", failure.code),
        Outcome::Jump { to, .. } => format!("jump to {to}"),
    }
}

#[cfg(test)]
mod tests;
