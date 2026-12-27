//! Host preflight probes: runs one POSIX shell script locally or over SSH and
//! turns its output into a `HostProbe` of resources, tools, and readiness gaps.

use std::collections::BTreeMap;
use std::process::Command;

use anyhow::{bail, Context, Result};
use bm_protocol::HostProbe;

const PROBE_TOOLS: &[&str] = &[
    "bm",
    "bm-tts",
    "ffmpeg",
    "sox",
    "curl",
    "python3",
    "uv",
    "git",
    "tailscale",
];

const LOW_DISK_BYTES: u64 = 10 * 1024 * 1024 * 1024;

const PROBE_SCRIPT: &str = r#"PATH="$HOME/.local/bin:$HOME/.bm/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
echo "host=$(hostname 2>/dev/null || uname -n 2>/dev/null || echo unknown)"
echo "uname=$(uname -sm)"
cpus=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 0)
echo "cpus=$cpus"
if [ -r /proc/meminfo ]; then
  ram_kb=$(awk '/^MemTotal:/ {print $2; exit}' /proc/meminfo 2>/dev/null)
  ram=$(( ${ram_kb:-0} * 1024 ))
else
  ram=$(sysctl -n hw.memsize 2>/dev/null || echo 0)
fi
echo "ram_bytes=$ram"
df_line=$(df -Pk / 2>/dev/null | awk 'NR==2 {print $4" "$2}')
free_kb=${df_line%% *}
total_kb=${df_line#* }
echo "disk_free_bytes=$(( ${free_kb:-0} * 1024 ))"
echo "disk_total_bytes=$(( ${total_kb:-0} * 1024 ))"
if command -v nvidia-smi >/dev/null 2>&1; then
  gpu=$(nvidia-smi --query-gpu=name --format=csv,noheader 2>/dev/null | head -n 1 | tr -d '\r')
  echo "gpu=$gpu"
else
  echo "gpu="
fi
for tool in bm bm-tts ffmpeg sox curl python3 uv git tailscale; do
  p=$(command -v "$tool" 2>/dev/null || true)
  echo "tool_$tool=$p"
done"#;

/// Probes the local machine.
pub fn probe_local() -> Result<HostProbe> {
    let output = Command::new("sh")
        .args(["-c", PROBE_SCRIPT])
        .output()
        .context("running local host probe")?;
    if !output.status.success() {
        bail!(
            "local host probe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    parse_probe_output("", &raw)
}

/// Probes a remote host over SSH, rejecting a key that others can read.
pub fn probe_ssh(host: &str, identity_file: Option<&str>) -> Result<HostProbe> {
    let host = host.trim();
    if host.is_empty() {
        bail!("host (user@host) is required");
    }
    let key = identity_file.map(str::trim).filter(|k| !k.is_empty());
    if let Some(key) = key {
        check_identity_permissions(key)?;
    }
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "ServerAliveInterval=5",
        "-o",
        "ServerAliveCountMax=2",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]);
    if let Some(key) = key {
        cmd.args(["-i", key]);
    }
    cmd.args([host, PROBE_SCRIPT]);
    let output = cmd
        .output()
        .with_context(|| format!("running ssh to {host}"))?;
    if !output.status.success() {
        bail!(
            "ssh {host} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    parse_probe_output(host, &raw)
}

#[cfg(unix)]
pub(crate) fn check_identity_permissions(path: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).with_context(|| format!("reading SSH key {path}"))?;
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        bail!("SSH private key {path} has overly open permissions ({mode:04o}); run chmod 600 {path}");
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn check_identity_permissions(_path: &str) -> Result<()> {
    Ok(())
}

pub(crate) fn parse_probe_output(host: &str, raw: &str) -> Result<HostProbe> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if let Some((key, value)) = line.split_once('=') {
            fields.insert(key.trim().to_owned(), value.to_owned());
        }
    }
    let uname = fields
        .get("uname")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .context("probe output is missing uname")?;
    let mut parts = uname.split_whitespace();
    let os_raw = parts.next().context("probe uname has no OS")?;
    let arch = parts.next().context("probe uname has no architecture")?;
    let os = os_raw.to_ascii_lowercase();
    let target = crate::provision::parse_uname(uname)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{os}-{arch}"));

    let host = if host.trim().is_empty() {
        fields
            .get("host")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "local".to_owned())
    } else {
        host.trim().to_owned()
    };

    let gpu = fields
        .get("gpu")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut tools = BTreeMap::new();
    for name in PROBE_TOOLS {
        let path = fields
            .get(&format!("tool_{name}"))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        tools.insert((*name).to_owned(), path);
    }

    let missing_conductor: Vec<String> = ["bm", "ffmpeg"]
        .into_iter()
        .filter(|name| tools.get(*name).is_none_or(Option::is_none))
        .map(str::to_owned)
        .collect();

    let mut missing_worker = Vec::new();
    let mut warnings = Vec::new();
    if tools.get("bm").is_none_or(Option::is_none) {
        missing_worker.push("bm".to_owned());
    }
    let has_tts = tools.get("bm-tts").is_some_and(Option::is_some);
    let has_uv = tools.get("uv").is_some_and(Option::is_some);
    if !has_tts && !has_uv {
        missing_worker.push("uv/python3".to_owned());
        warnings.push("neither bm-tts nor uv found; TTS may be unavailable".to_owned());
    }

    let disk_free_bytes = parse_u64(&fields, "disk_free_bytes");
    let disk_total_bytes = parse_u64(&fields, "disk_total_bytes");
    if disk_free_bytes < LOW_DISK_BYTES {
        warnings.push(format!(
            "low disk on /: {} free",
            human_bytes(disk_free_bytes)
        ));
    }
    if disk_total_bytes > 0 {
        let used = disk_total_bytes.saturating_sub(disk_free_bytes);
        let percent = used.saturating_mul(100) / disk_total_bytes;
        if percent > 85 {
            warnings.push(format!(
                "root disk {percent}% full ({} free of {})",
                human_bytes(disk_free_bytes),
                human_bytes(disk_total_bytes)
            ));
        }
    }

    Ok(HostProbe {
        host,
        os,
        target,
        cpus: parse_u32(&fields, "cpus"),
        ram_bytes: parse_u64(&fields, "ram_bytes"),
        disk_free_bytes,
        disk_total_bytes,
        gpu,
        tools,
        missing_conductor,
        missing_worker,
        warnings,
    })
}

fn parse_u64(fields: &BTreeMap<String, String>, key: &str) -> u64 {
    fields
        .get(key)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn parse_u32(fields: &BTreeMap<String, String>, key: &str) -> u32 {
    fields
        .get(key)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(0)
}

fn human_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB)
    } else {
        format!("{:.0} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests;
