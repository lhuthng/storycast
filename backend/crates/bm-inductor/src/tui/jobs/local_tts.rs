//! Offline local synthesis through the pure-Rust `bm-tts` sidecar.
//!
//! The TUI starts a private sidecar on a free loopback port for one preview or
//! segment, then shuts it down. No Python runtime is involved.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Render `text` with `voice` on this machine and return WAV bytes.
pub(crate) fn synth(layout: &bm_core::Layout, voice: &str, text: &str) -> Result<Vec<u8>, String> {
    if let Some(missing) = layout.missing_tts_model_file() {
        return Err(format!(
            "{} model is not ready (missing {}) — download the {} model in the dashboard",
            layout.engine, missing, layout.engine
        ));
    }
    let bin = layout.sidecar_binary();
    if !bin.is_file() {
        return Err(format!(
            "no TTS sidecar at {} — build it with `make build`",
            bin.display()
        ));
    }
    let port = free_port()?;
    let base = format!("http://127.0.0.1:{port}");
    let (_bin, args) = layout.sidecar_command(port, bm_core::config::tts_threads());
    let lib_dir = layout.tts_lib_dir();
    let mut command = Command::new(&bin);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    prepend_lib(&mut command, "LD_LIBRARY_PATH", &lib_dir);
    prepend_lib(&mut command, "DYLD_LIBRARY_PATH", &lib_dir);
    let child = command
        .spawn()
        .map_err(|e| format!("starting TTS sidecar {}: {e}", bin.display()))?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(600))
        .no_proxy()
        .build()
        .map_err(|e| format!("building local TTS client: {e}"))?;
    let mut sidecar = Sidecar {
        child,
        client: &client,
        base: &base,
    };
    sidecar.run(layout, voice, text)
}

fn free_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("finding a local port for the TTS sidecar: {e}"))
}

fn prepend_lib(command: &mut Command, key: &str, dir: &Path) {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(old) = std::env::var_os(key) {
        paths.extend(std::env::split_paths(&old));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        command.env(key, joined);
    }
}

struct Sidecar<'a> {
    child: Child,
    client: &'a reqwest::blocking::Client,
    base: &'a str,
}

impl Sidecar<'_> {
    fn run(
        &mut self,
        layout: &bm_core::Layout,
        voice: &str,
        text: &str,
    ) -> Result<Vec<u8>, String> {
        let result = self.request(layout, voice, text);
        self.stop();
        result
    }

    fn request(
        &mut self,
        layout: &bm_core::Layout,
        voice: &str,
        text: &str,
    ) -> Result<Vec<u8>, String> {
        self.wait_ready()?;
        let body = serde_json::json!({
            "text": text,
            "voice": voice,
            "temperature": 0.8,
            "silence_p": 0.15,
            "engine": layout.engine,
        });
        let resp = self
            .client
            .post(format!("{}/infer", self.base))
            .json(&body)
            .send()
            .map_err(|e| format!("POST /infer failed: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            let detail = resp.text().unwrap_or_default();
            let detail = bm_core::util::head_chars(detail.trim(), 300);
            return Err(format!("TTS error {status}: {detail}"));
        }
        let bytes = resp
            .bytes()
            .map_err(|e| format!("reading preview wav: {e}"))?
            .to_vec();
        if bytes.is_empty() {
            return Err("TTS returned no audio".into());
        }
        Ok(bytes)
    }

    fn wait_ready(&mut self) -> Result<(), String> {
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!(
                    "TTS sidecar exited before ready ({status}){}",
                    self.stderr_note()
                ));
            }
            let up = self
                .client
                .get(format!("{}/health", self.base))
                .timeout(Duration::from_secs(2))
                .send()
                .map(|r| r.status().is_success())
                .unwrap_or(false);
            if up {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(240) {
                return Err("TTS sidecar did not become ready within 240s".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn stderr_note(&mut self) -> String {
        let Some(mut pipe) = self.child.stderr.take() else {
            return String::new();
        };
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut pipe, &mut text);
        let text = text.trim();
        if text.is_empty() {
            String::new()
        } else {
            format!(": {}", bm_core::util::head_chars(text, 240))
        }
    }

    fn stop(&mut self) {
        let _ = self
            .client
            .post(format!("{}/shutdown", self.base))
            .timeout(Duration::from_secs(5))
            .send();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
