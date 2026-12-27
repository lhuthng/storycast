//! `bm host probe`: preflight dependencies and resources for a local or SSH host.

use anyhow::Result;
use bm_kernel::HostProbe;
use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum HostCmd {
    /// Probe CPU, RAM, disk, GPU, and required tools on a host.
    Probe {
        /// SSH host (`user@host`); omit to probe this machine.
        host: Option<String>,
        /// SSH private key path.
        #[arg(short = 'i', long)]
        identity_file: Option<String>,
        /// Print the probe as JSON.
        #[arg(long)]
        json: bool,
    },
}

pub(crate) fn run(command: HostCmd) -> Result<()> {
    match command {
        HostCmd::Probe {
            host,
            identity_file,
            json,
        } => {
            let probe = match host {
                Some(host) => bm_kernel::probe_ssh(&host, identity_file.as_deref())?,
                None => bm_kernel::probe_local()?,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&probe)?);
            } else {
                print_summary(&probe);
            }
            Ok(())
        }
    }
}

fn print_summary(probe: &HostProbe) {
    println!(
        "host: {} ({} / {})",
        probe.host, probe.os, probe.target
    );
    println!(
        "resources: {} cpus · {} ram · {} free / {} disk",
        probe.cpus,
        gib(probe.ram_bytes),
        gib(probe.disk_free_bytes),
        gib(probe.disk_total_bytes)
    );
    if let Some(gpu) = &probe.gpu {
        println!("gpu: {gpu}");
    }
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for (name, path) in &probe.tools {
        match path {
            Some(path) => present.push(format!("{name}={path}")),
            None => missing.push(name.as_str()),
        }
    }
    if present.is_empty() {
        println!("tools present: none");
    } else {
        println!("tools present: {}", present.join(", "));
    }
    if !missing.is_empty() {
        println!("tools missing: {}", missing.join(", "));
    }
    if !probe.missing_conductor.is_empty() {
        println!(
            "missing for conductor: {}",
            probe.missing_conductor.join(", ")
        );
    }
    if !probe.missing_worker.is_empty() {
        println!("missing for worker: {}", probe.missing_worker.join(", "));
    }
    for warning in &probe.warnings {
        println!("warning: {warning}");
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}
