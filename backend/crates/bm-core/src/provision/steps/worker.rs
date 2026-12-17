use super::*;
use anyhow::Result;

pub const WORKER_PATTERN: &str = "bm-agent.*worke[r]";

pub fn worker_check_script() -> String {
    format!("pgrep -f '{WORKER_PATTERN}' | tr '\\n' ',' | sed 's/,$//;s/^/ALREADY:/'")
}

/// The remote half of a worker launch. No inductor URL is passed: a worker
/// answers the inductor and never dials it.
pub fn worker_launch_script(addr: &str, expires_at: Option<u64>) -> String {
    let start = format!(
        "cd \"$HOME/{d}\" && nohup ./bm-agent --root \"$HOME/{d}\" worker --serve-tasks {p} --addr {} >> agent.log 2>&1 & echo STARTED:$!",
        shell_quote(addr),
        d = REMOTE_DIR,
        p = bm_proto::DEFAULT_TASK_PORT,
    );
    let Some(at) = expires_at else {
        return start;
    };
    let secs = at.saturating_sub(bm_proto::now_secs());
    format!(
        "{start}; ( sleep {secs}; pkill -f '{WORKER_PATTERN}' >/dev/null 2>&1 || true; \
         sync; sudo -n shutdown -h now >/dev/null 2>&1 || true ) >/dev/null 2>&1 &"
    )
}

fn stop_for_restart_script() -> String {
    format!(
        "command -v pgrep >/dev/null 2>&1 || {{ echo WORKER-NO-PGREP; exit 0; }}; \
         pids=$(pgrep -f '{p}' 2>/dev/null | tr '\\n' ' '); \
         if [ -z \"$pids\" ]; then echo WORKER-NONE; exit 0; fi; \
         kill $pids 2>/dev/null || true; sleep 1; \
         pids=$(pgrep -f '{p}' 2>/dev/null | tr '\\n' ' '); \
         if [ -n \"$pids\" ]; then kill -9 $pids 2>/dev/null || true; sleep 1; fi; \
         left=$(pgrep -f '{p}' 2>/dev/null | wc -l | tr -d ' '); \
         echo \"WORKER-STOPPED:$left\"",
        p = WORKER_PATTERN
    )
}

#[derive(Debug, PartialEq, Eq)]
enum StopOutcome {
    NotRunning,
    Stopped,
}

fn parse_stop_outcome(stdout: &str) -> Result<StopOutcome> {
    let line = stdout
        .lines()
        .map(str::trim)
        .rev()
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if line == "WORKER-NONE" {
        return Ok(StopOutcome::NotRunning);
    }
    if line == "WORKER-NO-PGREP" {
        anyhow::bail!("pgrep is missing on the box, so the running worker cannot be found");
    }
    if let Some(left) = line.strip_prefix("WORKER-STOPPED:") {
        let left: u32 = left
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("unreadable worker stop count: {line}"))?;
        if left > 0 {
            anyhow::bail!("old worker would not stop ({left} process(es) still running)");
        }
        return Ok(StopOutcome::Stopped);
    }
    anyhow::bail!(
        "unexpected worker stop output: {}",
        crate::util::head_chars(line, 120)
    )
}

fn restart_worker_with<F>(mut run: F, addr: &str, expires_at: Option<u64>) -> Result<Option<String>>
where
    F: FnMut(&str, u64) -> Result<(i32, String, String)>,
{
    let (code, stdout, stderr) = run(&stop_for_restart_script(), 30)?;
    if code != 0 {
        anyhow::bail!(
            "worker stop exited {code}: {}",
            crate::util::head_chars(stderr.trim(), 200)
        );
    }
    if parse_stop_outcome(&stdout)? == StopOutcome::NotRunning {
        return Ok(None);
    }
    let (code, stdout, stderr) = run(&worker_launch_script(addr, expires_at), 60)?;
    if code != 0 {
        anyhow::bail!(
            "worker launch exited {code}: {}",
            crate::util::head_chars(stderr.trim(), 200)
        );
    }
    let out = stdout.trim();
    let pid = out
        .strip_prefix("STARTED:")
        .map(str::trim)
        .filter(|pid| !pid.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "unexpected worker start output: {}",
                crate::util::head_chars(out, 120)
            )
        })?;
    Ok(Some(pid.to_string()))
}

impl Ssh {
    /// Stop a running worker and launch it again on the installed binary.
    pub fn restart_worker_if_running(
        &self,
        addr: &str,
        expires_at: Option<u64>,
    ) -> Result<Option<String>> {
        restart_worker_with(|script, secs| self.run(script, secs), addr, expires_at)
    }
}

#[cfg(test)]
mod tests;
