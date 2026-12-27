//! Managed local SSH port-forward tunnel for remote Conductor connections.

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(75);

/// Holds an `ssh -N -L ...` child forwarding a local ephemeral port to the remote Conductor.
pub struct SshTunnel {
    local_port: u16,
    child: Child,
    reader: Option<JoinHandle<()>>,
}

impl SshTunnel {
    /// Opens a loopback tunnel to `127.0.0.1:<remote_port>` on `ssh_host`.
    pub fn open(ssh_host: &str, ssh_key: Option<&str>, remote_port: u16) -> Result<Self> {
        let local_port = free_local_port()?;
        let mut cmd = Command::new("ssh");
        cmd.arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("ExitOnForwardFailure=yes")
            .arg("-o")
            .arg("StrictHostKeyChecking=accept-new")
            .arg("-N")
            .arg("-L")
            .arg(format!(
                "127.0.0.1:{local_port}:127.0.0.1:{remote_port}"
            ));
        if let Some(key) = ssh_key.map(str::trim).filter(|k| !k.is_empty()) {
            cmd.arg("-i").arg(key);
        }
        cmd.arg(ssh_host)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawning ssh tunnel to {ssh_host}"))?;
        let stderr = Arc::new(Mutex::new(String::new()));
        let reader = child.stderr.take().map(|pipe| {
            let stderr = Arc::clone(&stderr);
            std::thread::spawn(move || drain_stderr(pipe, stderr))
        });

        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let msg = finish_stderr(reader, &stderr);
                bail!(
                    "ssh tunnel exited early ({status}){}",
                    detail_suffix(&msg)
                );
            }
            if TcpStream::connect_timeout(
                &SocketAddr::from(([127, 0, 0, 1], local_port)),
                Duration::from_millis(200),
            )
            .is_ok()
            {
                return Ok(Self {
                    local_port,
                    child,
                    reader,
                });
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                let msg = finish_stderr(reader, &stderr);
                bail!(
                    "ssh tunnel to {ssh_host} did not open local port {local_port} in time{}",
                    detail_suffix(&msg)
                );
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn free_local_port() -> Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).context("binding local ephemeral port")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

fn drain_stderr(mut pipe: impl Read, stderr: Arc<Mutex<String>>) {
    let mut buf = [0u8; 512];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut guard = stderr.lock().unwrap_or_else(|e| e.into_inner());
                guard.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        }
    }
}

fn finish_stderr(reader: Option<JoinHandle<()>>, stderr: &Arc<Mutex<String>>) -> String {
    if let Some(reader) = reader {
        let _ = reader.join();
    }
    stderr
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .trim()
        .to_owned()
}

fn detail_suffix(msg: &str) -> String {
    if msg.is_empty() {
        String::new()
    } else {
        format!(": {msg}")
    }
}
