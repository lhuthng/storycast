use super::stage::tts_binary_for;
use super::stage::tts_runtime_dir;
use super::stage::{agent_binary_for, agent_binary_on_disk};
use super::*;

/// What one provision run concluded.
pub struct ProvisionOutcome {
    /// The post-provision probe says the box runs this exact agent build with
    pub ready: bool,
    /// ssh answered at all.
    pub reachable: bool,
    /// The log, one line per step, prefixed with the address.
    pub lines: Vec<String>,
    /// Why the run stopped, when it stopped before a step could log it
    pub stop: Option<String>,
}

/// A run that stopped before any step: the message is logged *and* carried,
pub(crate) fn stopped(
    log: &mut bm_core::provision::LiveLog,
    addr: &str,
    why: impl std::fmt::Display,
    reachable: bool,
) -> ProvisionOutcome {
    let why = why.to_string();
    log.push(format!("[{addr}] {why}"));
    ProvisionOutcome {
        ready: false,
        reachable,
        stop: Some(why),
        lines: std::mem::take(&mut log.lines),
    }
}

/// Blocking provision run shared by the CLI and the TUI background task.
#[allow(clippy::too_many_arguments)]
pub fn provision_machine(
    layout: &Layout,
    machine: &Machine,
    force: bool,
    // A `:B` catch-up starts on the staged agent; an operator provision
    // rebuilds a stale one first.
    rebuild_agent: bool,
    live: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    // `owner/name` of the releases hosting the model artifact, for a one-shot
    release_repo: Option<String>,
) -> ProvisionOutcome {
    let addr = machine.addr.as_str();
    if bm_core::is_local_node(addr) {
        // No mirror to fill: the local worker runs in place from this repo
        return ProvisionOutcome {
            ready: true,
            reachable: true,
            stop: None,
            lines: vec![format!(
                "[{addr}] local machine — runs from the repo, nothing to provision"
            )],
        };
    }
    use bm_core::provision::{provision, LiveLog};
    let mut log = LiveLog::new(live.clone());
    let transport = match transport_for(layout, machine) {
        Ok(t) => t,
        Err(e) => return stopped(&mut log, addr, e, false),
    };
    let pre = transport.probe(&layout.engine);
    log.push(format!("[{addr}] {}", pre.summary()));
    // Unreachable means nothing downstream can run: no platform was learned
    if !pre.reachable {
        return stopped(
            &mut log,
            addr,
            format!(
                "cannot provision: the box never answered ({}) — check it is up, and that its address is reachable from here (an EC2 private IP like 172.31.x.x is only routable from inside the VPC; the pool prefers public IPs)",
                pre.note
            ),
            false,
        );
    }
    // The binding **in force**, not the checkout pointer: a workspace's own
    let binding = match bm_core::profile::in_force(layout)
        .ok()
        .filter(|b| !b.is_unset())
    {
        Some(b) => b,
        None => {
            return stopped(
                &mut log,
                addr,
                "no local profile loaded — load one first (`:profile` in the dashboard; `tools/profile.sh fetch/unpack <name>`) — workers verify it at startup",
                true,
            );
        }
    };
    log.push(format!(
        "[{addr}] profile: {} ({})",
        bm_core::profile::label(&binding),
        &binding.pack.hash[..12.min(binding.pack.hash.len())]
    ));
    let (binary, binary_fresh) = match if rebuild_agent {
        agent_binary_for(pre.os.as_str(), pre.arch.as_str(), layout).map(|b| (b, true))
    } else {
        agent_binary_on_disk(pre.os.as_str(), pre.arch.as_str(), layout)
    } {
        Ok(b) => b,
        Err(e) => return stopped(&mut log, addr, e, true),
    };
    log.push(format!("[{addr}] agent binary: {}", binary.display()));
    if !rebuild_agent && !binary_fresh {
        log.push(format!(
            "[{addr}] staged bm-agent is older than its sources — starting on the last one built; p rebuilds and deploys it"
        ));
    }
    let tts = match tts_binary_for(pre.os.as_str(), pre.arch.as_str(), layout, &mut log, addr) {
        Ok(b) => b,
        Err(e) => return stopped(&mut log, addr, e, true),
    };
    log.push(format!("[{addr}] tts sidecar: {}", tts.display()));
    let mut m = machine.clone();
    m.tts_url = Some("http://127.0.0.1:8818".into());
    // The policy decides *what this box is handed* (`provision` plans the
    carry_task_policy(&mut m, layout);
    let done = provision(
        &m,
        transport,
        layout,
        &binary,
        &tts,
        tts_runtime_dir(pre.os.as_str(), pre.arch.as_str(), layout).as_deref(),
        env!("CARGO_PKG_VERSION"),
        force,
        Some(pre),
        live,
        release_repo.as_deref(),
    );
    let bm_core::provision::Provisioned {
        probe: after,
        mut lines,
        worker_restart_failed,
    } = done;
    // Already streamed live inside `provision`, collect silently here.
    log.lines.append(&mut lines);
    ProvisionOutcome {
        ready: after.provision_configured(&layout.engine, env!("CARGO_PKG_VERSION"))
            && worker_restart_failed.is_none(),
        reachable: true,
        stop: worker_restart_failed,
        lines: log.lines,
    }
}

/// The transport a box's provider dictates: ssh where the provider gives an
/// address, its own exec API where it does not.
pub(crate) fn transport_for(
    layout: &Layout,
    m: &Machine,
) -> Result<bm_core::provision::Ssh, String> {
    use bm_core::provision::{Exec, Ssh};
    if m.provider.as_deref() != Some(bm_core::cloud::Provider::InstaBox.as_str()) {
        return Ok(Ssh::for_machine(m));
    }
    let Some(id) = m
        .provider_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Err(
            "this box has no provider id, so the InstaBox API cannot address it — relaunch it"
                .into(),
        );
    };
    let cfg = crate::cloud::instabox::InstaboxConfig::load(&layout.root);
    let key = cfg.key();
    if key.is_empty() {
        return Err(format!(
            "no InstaBox key — `ibx login` (`:ibx`) stores one in {}",
            crate::cloud::instabox::InstaboxConfig::path(&layout.root).display()
        ));
    }
    Ok(Ssh::over_exec(m, Exec::new(&cfg.api_url, &key, id)))
}

/// A re-provision must not reset the operator's work policy: the machine
pub(crate) fn carry_task_policy(m: &mut Machine, layout: &Layout) {
    if m.task_policy.is_none() {
        m.task_policy = bm_core::provision::load_boxes(&layout.machines())
            .iter()
            .find(|b| b.addr == m.addr)
            .and_then(|b| b.task_policy.clone());
    }
}

pub(crate) fn check_bins() -> anyhow::Result<()> {
    for bin in ["ssh", "rsync", "ffmpeg"] {
        let found = std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).any(|d| d.join(bin).is_file()))
            .unwrap_or(false);
        if !found {
            anyhow::bail!(
                "{bin} not found on PATH: provisioning needs ssh/rsync, merging needs ffmpeg"
            );
        }
    }
    Ok(())
}
