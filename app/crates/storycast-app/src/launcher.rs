//! Local Conductor process launcher, lock-file inspection, and external editor helper.

use crate::app_config::ExternalEditor;
use anyhow::{bail, Context, Result};
use bm_protocol::ConductorLock;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Result of checking a workspace's `.conductor.lock` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockStatus {
    /// No `.conductor.lock` exists.
    Absent,
    /// Lock exists and its PID appears alive.
    Running(ConductorLock),
    /// Lock exists but its PID is no longer alive.
    Stale(ConductorLock),
}

/// Reads `.conductor.lock` and checks whether the recorded PID is still alive.
pub fn inspect_lock(workspace_dir: &Path) -> LockStatus {
    let Ok(lock) = ConductorLock::read(workspace_dir) else {
        return LockStatus::Absent;
    };
    if is_pid_alive(lock.pid) {
        LockStatus::Running(lock)
    } else {
        LockStatus::Stale(lock)
    }
}

/// Locates the `bm` binary in the shared Store, next to this app, or on `PATH`.
pub fn find_bm_binary(store_dir: &Path) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "bm.exe" } else { "bm" };
    let store_bin = store_dir.join("bin").join(exe_name);
    if store_bin.is_file() {
        return Some(store_bin);
    }
    if let Ok(self_exe) = std::env::current_exe() {
        if let Some(parent) = self_exe.parent() {
            let sibling = parent.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    // Dev convenience: check repo-local backend/target/{debug,release}/bm.
    for rel in ["backend/target/debug", "backend/target/release"] {
        let p = PathBuf::from(rel).join(exe_name);
        if p.is_file() {
            return Some(p);
        }
    }
    which_on_path(exe_name)
}

/// Spawns a detached local `bm conductor` process for `workspace_dir`.
pub fn spawn_local_conductor(
    bm_bin: &Path,
    store_dir: &Path,
    workspace_dir: &Path,
) -> Result<Child> {
    if let LockStatus::Stale(_) = inspect_lock(workspace_dir) {
        ConductorLock::remove(workspace_dir);
    }
    let mut cmd = Command::new(bm_bin);
    cmd.arg("--home")
        .arg(store_dir)
        .arg("conductor")
        .arg("--workspace")
        .arg(workspace_dir)
        .arg("--bind")
        .arg("127.0.0.1:0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Detach into its own process group so quitting/Ctrl-C on the app leaves Conductor running.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("spawning {} conductor", bm_bin.display()))
}

/// Spawns a detached local `bm worker join` process for this device.
pub fn spawn_device_worker(
    bm_bin: &Path,
    store_dir: &Path,
    join_token: &str,
    chatterbox_backend: Option<&str>,
) -> Result<Child> {
    let log_dir = store_dir.join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let stderr = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(log_dir.join("device-worker.log"))
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let mut cmd = Command::new(bm_bin);
    cmd.arg("--home")
        .arg(store_dir)
        .arg("worker")
        .arg("join")
        .arg(join_token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr);
    if let Some(backend) = chatterbox_backend.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("STORYCAST_BACKEND_CHATTERBOX", backend);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("spawning {} worker", bm_bin.display()))
}

/// Expands a leading `~/` against the current home directory.
pub fn expand_tilde(path: &str) -> String {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).display().to_string();
        }
    }
    path.to_owned()
}

/// Reads PIDs saved one per line, skipping invalid entries.
pub fn read_pid_file(path: &Path) -> Vec<u32> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .filter(|pid| *pid != 0)
        .collect()
}

/// Writes PIDs one per line, creating parent folders.
pub fn write_pid_file(path: &Path, pids: &[u32]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let text = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(path, format!("{text}\n"))
        .with_context(|| format!("writing {}", path.display()))
}

/// Installs and starts a worker over SSH from this machine, using an explicit token.
pub fn provision_remote_worker(
    bm_bin: &Path,
    store_dir: &Path,
    host: &str,
    alias: &str,
    identity_file: Option<&str>,
    token: &str,
) -> Result<String> {
    let mut cmd = Command::new(bm_bin);
    cmd.arg("--home")
        .arg(store_dir)
        .arg("worker")
        .arg("provision")
        .arg(host)
        .arg("--name")
        .arg(alias)
        .arg("--token")
        .arg(token)
        .arg("--dir")
        .arg("~/bm-worker");
    if let Some(key) = identity_file.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.arg("--identity-file").arg(key);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = cmd
        .output()
        .with_context(|| format!("running {} worker provision", bm_bin.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let msg = if stderr.is_empty() { stdout } else { stderr };
        bail!("worker provision failed: {msg}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Probes an SSH host from this machine through `bm host probe --json`.
pub fn probe_remote_host(
    bm_bin: &Path,
    store_dir: &Path,
    host: &str,
    identity_file: Option<&str>,
) -> Result<bm_protocol::HostProbe> {
    let mut cmd = Command::new(bm_bin);
    cmd.arg("--home")
        .arg(store_dir)
        .arg("host")
        .arg("probe")
        .arg(host)
        .arg("--json");
    if let Some(key) = identity_file.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.arg("--identity-file").arg(key);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = cmd
        .output()
        .with_context(|| format!("running {} host probe", bm_bin.display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        bail!("{stderr}");
    }
    serde_json::from_slice(&out.stdout).context("parsing host probe JSON")
}

/// Stops the worker recorded in `<dir>/worker.pid` on an SSH host.
pub fn stop_remote_worker(host: &str, identity_file: Option<&str>, dir: &str) -> Result<()> {
    let dest = match dir.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", shell_single_quote(rest)),
        None => shell_single_quote(dir),
    };
    let script = format!(
        "if [ -f {dest}/worker.pid ]; then old=$(cat {dest}/worker.pid 2>/dev/null || true); if [ -n \"$old\" ]; then kill \"$old\" 2>/dev/null || true; fi; rm -f {dest}/worker.pid; fi"
    );
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]);
    if let Some(key) = identity_file.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.arg("-i").arg(key);
    }
    cmd.arg(host).arg(&script);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let out = cmd
        .output()
        .with_context(|| format!("running ssh to {host}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        bail!("ssh {host} failed: {err}");
    }
    Ok(())
}

fn shell_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Returns a copy of `token` whose `at` address points to `addr`.
pub fn retarget_join_token(token: &str, addr: &str) -> Result<String> {
    use base64::Engine as _;
    let text = token.trim();
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(text))
        .context("decoding join token")?;
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parsing join token")?;
    let object = value
        .as_object_mut()
        .context("join token is not a JSON object")?;
    object.insert(
        "at".to_owned(),
        serde_json::Value::String(addr.to_owned()),
    );
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&value).context("encoding join token")?))
}

/// Downloads the newest release `bm` for this platform into `<store_dir>/bin/bm`.
pub fn install_local_bm(store_dir: &Path, release_repo: &str) -> Result<String> {
    let target = local_release_target().context("unsupported platform for bm download")?;
    let client = reqwest::blocking::Client::builder()
        .user_agent("storycast-app")
        .timeout(Duration::from_secs(180))
        .build()
        .context("building HTTP client")?;
    let api = format!("https://api.github.com/repos/{release_repo}/releases?per_page=10");
    let releases: serde_json::Value = client
        .get(&api)
        .header("Accept", "application/vnd.github+json")
        .send()
        .with_context(|| format!("fetching releases for {release_repo}"))?
        .error_for_status()
        .with_context(|| format!("releases request for {release_repo}"))?
        .json()
        .context("parsing GitHub releases response")?;
    let releases = releases
        .as_array()
        .context("unexpected GitHub releases response")?;
    let picked = pick_release(releases, target).with_context(|| {
        format!("no GitHub release asset for {target} in {release_repo}")
    })?;
    let (bytes, expected) = fetch_release_asset(&client, &picked, target)?;
    let actual = sha256_hex(&bytes);
    if !actual.eq_ignore_ascii_case(&expected) {
        bail!(
            "checksum mismatch for {}: expected {expected}, got {actual}",
            picked.asset_name
        );
    }
    let binary = extract_bm_binary(&bytes, &picked.asset_name)?;
    let bin_dir = store_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).with_context(|| format!("creating {}", bin_dir.display()))?;
    let dest = bin_dir.join(if cfg!(windows) { "bm.exe" } else { "bm" });
    let tmp = dest.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, &binary).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, &dest).with_context(|| format!("installing {}", dest.display()))?;
    Ok(format!(
        "installed {} ({target}) -> {}",
        picked.tag,
        dest.display()
    ))
}

struct PickedRelease {
    tag: String,
    asset_name: String,
    manifest_url: Option<String>,
    direct_url: Option<String>,
    sums_url: Option<String>,
}

fn pick_release(releases: &[serde_json::Value], target: &str) -> Option<PickedRelease> {
    let asset_name = if target.starts_with("windows") {
        format!("bm-{target}.zip")
    } else {
        format!("bm-{target}.tar.gz")
    };
    for rel in releases {
        let Some(assets) = rel.get("assets").and_then(|v| v.as_array()) else {
            continue;
        };
        let tag = rel
            .get("tag_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        let mut manifest_url = None;
        let mut direct_url = None;
        let mut sums_url = None;
        for asset in assets {
            let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let url = asset
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            match name {
                "manifest.json" => manifest_url = url,
                "SHA256SUMS" => sums_url = url,
                _ if name == asset_name => direct_url = url,
                _ => {}
            }
        }
        if direct_url.is_some() {
            return Some(PickedRelease {
                tag,
                asset_name,
                manifest_url,
                direct_url,
                sums_url,
            });
        }
    }
    None
}

fn fetch_release_asset(
    client: &reqwest::blocking::Client,
    picked: &PickedRelease,
    target: &str,
) -> Result<(Vec<u8>, String)> {
    if let Some(manifest_url) = &picked.manifest_url {
        let manifest: serde_json::Value = client
            .get(manifest_url)
            .send()
            .with_context(|| format!("downloading {manifest_url}"))?
            .error_for_status()
            .with_context(|| format!("downloading {manifest_url}"))?
            .json()
            .context("parsing release manifest")?;
        let entry = manifest
            .get("assets")
            .and_then(|a| a.get(target))
            .with_context(|| format!("manifest for {target} missing"))?;
        let sha = entry
            .get("sha256")
            .and_then(|v| v.as_str())
            .context("manifest entry missing sha256")?
            .to_owned();
        let url = entry
            .get("url")
            .and_then(|v| v.as_str())
            .context("manifest entry missing url")?;
        let bytes = fetch_bytes(client, url)?;
        return Ok((bytes, sha));
    }
    let url = picked
        .direct_url
        .as_deref()
        .context("release has neither manifest nor direct asset")?;
    let bytes = fetch_bytes(client, url)?;
    let sums = match &picked.sums_url {
        Some(url) => fetch_bytes(client, url)?,
        None => bail!("release {} has no SHA256SUMS asset", picked.tag),
    };
    let sha = parse_sha256_sums(&String::from_utf8_lossy(&sums), &picked.asset_name)
        .with_context(|| format!("{} is in SHA256SUMS", picked.asset_name))?;
    Ok((bytes, sha))
}

fn fetch_bytes(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let response = client
        .get(url)
        .send()
        .with_context(|| format!("downloading {url}"))?;
    if !response.status().is_success() {
        bail!("{url} answered {}", response.status());
    }
    Ok(response
        .bytes()
        .with_context(|| format!("reading {url}"))?
        .to_vec())
}

fn parse_sha256_sums(text: &str, file: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == file).then(|| hash.to_ascii_lowercase())
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn local_release_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x86_64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("windows", "x86_64") => Some("windows-x86_64"),
        _ => None,
    }
}

fn extract_bm_binary(bytes: &[u8], asset_name: &str) -> Result<Vec<u8>> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!(
        "storycast-bm-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&tmp_dir)
        .with_context(|| format!("creating {}", tmp_dir.display()))?;
    let result = (|| -> Result<Vec<u8>> {
        let archive = tmp_dir.join(asset_name);
        std::fs::write(&archive, bytes)
            .with_context(|| format!("writing {}", archive.display()))?;
        let wanted = if asset_name.ends_with(".zip") {
            "bm.exe"
        } else {
            "bm"
        };
        let status = if asset_name.ends_with(".zip") {
            Command::new("unzip")
                .arg("-o")
                .arg("-q")
                .arg(&archive)
                .arg("-d")
                .arg(&tmp_dir)
                .status()
                .context("running unzip")?
        } else {
            Command::new("tar")
                .arg("-xzf")
                .arg(&archive)
                .arg("-C")
                .arg(&tmp_dir)
                .status()
                .context("running tar")?
        };
        if !status.success() {
            bail!("could not extract {asset_name} ({status})");
        }
        let extracted = tmp_dir.join(wanted);
        std::fs::read(&extracted)
            .with_context(|| format!("{asset_name} holds no {wanted}"))
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
}

/// Opens a script file or directory in the user's configured external editor.
pub fn open_in_editor(editor: &ExternalEditor, path: &Path) -> Result<()> {
    let cmd = editor.command();
    if cmd.trim().is_empty() {
        bail!("no external editor configured");
    }
    Command::new(cmd)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("launching {cmd} for {}", path.display()))?;
    Ok(())
}

/// Opens a remote SSH file in the user's configured external editor:
/// - Zed (`ssh://`) and VS Code (`--remote`) open natively over SSH.
/// - Custom/local editors fetch a read-only copy via `scp` into `cache_dir` and open it locally.
pub fn open_remote_in_editor(
    editor: &ExternalEditor,
    ssh_host: &str,
    ssh_key: Option<&str>,
    remote_path: &str,
    cache_dir: &Path,
) -> Result<()> {
    let cmd = editor.command();
    if cmd.trim().is_empty() {
        bail!("no external editor configured");
    }
    let normalized = if remote_path.starts_with('/') {
        remote_path.to_owned()
    } else {
        format!("/{remote_path}")
    };
    let has_custom_key = ssh_key.is_some_and(|k| !k.trim().is_empty());
    match editor {
        ExternalEditor::Zed if !has_custom_key => {
            Command::new(cmd)
                .arg(format!("ssh://{ssh_host}{normalized}"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("launching {cmd} for remote {ssh_host}:{normalized}"))?;
            Ok(())
        }
        ExternalEditor::VsCode if !has_custom_key => {
            Command::new(cmd)
                .arg("--remote")
                .arg(format!("ssh-remote+{ssh_host}"))
                .arg(&normalized)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("launching {cmd} for remote {ssh_host}:{normalized}"))?;
            Ok(())
        }
        _ => {
            let safe_host: String = ssh_host
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' })
                .collect();
            let file_name = Path::new(&normalized)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("script.lua");
            let dest_dir = cache_dir.join("remote-scripts").join(safe_host);
            std::fs::create_dir_all(&dest_dir)
                .with_context(|| format!("creating {}", dest_dir.display()))?;
            let dest = dest_dir.join(file_name);

            let mut scp = Command::new("scp");
            scp.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
            if let Some(key) = ssh_key.map(str::trim).filter(|k| !k.is_empty()) {
                scp.args(["-i", key]);
            }
            let status = scp
                .arg(format!("{ssh_host}:{normalized}"))
                .arg(&dest)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .with_context(|| format!("running scp for {ssh_host}:{normalized}"))?;
            if !status.success() {
                bail!("scp failed with exit status {status}");
            }
            open_in_editor(editor, &dest)
        }
    }
}

/// Reveals a file or directory in the platform file manager (Finder on macOS).
pub fn reveal_in_finder(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    let (cmd, args) = ("open", vec!["-R".to_owned(), path.display().to_string()]);
    #[cfg(target_os = "windows")]
    let (cmd, args) = ("explorer", vec![format!("/select,{}", path.display())]);
    #[cfg(all(unix, not(target_os = "macos")))]
    let (cmd, args) = ("xdg-open", vec![path.display().to_string()]);

    Command::new(cmd)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("revealing {}", path.display()))?;
    Ok(())
}

/// Opens a native file picker for choosing an SSH private key file.
pub fn pick_ssh_key_file() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .arg("-e")
            .arg("POSIX path of (choose file with prompt \"Select SSH Private Key\" default location (POSIX file (POSIX path of (path to home folder) & \".ssh\")))")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if path.is_empty() { None } else { Some(path) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Opens a native folder picker for selecting the shared Store directory.
pub fn pick_store_folder() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .arg("-e")
            .arg("POSIX path of (choose folder with prompt \"Select Shared Resource Root (Store)\")")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if path.is_empty() {
            None
        } else {
            Some(PathBuf::from(path))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Opens a native file picker for selecting a `.storycast` workspace descriptor.
pub fn pick_storycast_file() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .arg("-e")
            .arg("POSIX path of (choose file with prompt \"Open Storycast Workspace (.storycast)\")")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if path.is_empty() {
            None
        } else {
            Some(PathBuf::from(path))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Holds a macOS `caffeinate -di` child process to prevent sleep while active.
pub struct KeepAwakeGuard {
    #[cfg(target_os = "macos")]
    child: Option<Child>,
}

impl Default for KeepAwakeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwakeGuard {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            child: None,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        #[cfg(target_os = "macos")]
        {
            if enabled {
                if self.child.is_none() {
                    self.child = Command::new("caffeinate")
                        .arg("-di")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .ok();
                }
            } else if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = enabled;
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        self.set_enabled(false);
    }
}

/// Copies text to the OS clipboard (`pbcopy` on macOS).
pub fn copy_to_clipboard(text: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        let mut child = Command::new("pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("spawning pbcopy")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        }
        let _ = child.wait();
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = text;
        bail!("clipboard copy not implemented on this OS")
    }
}

/// Sends a best-effort native desktop notification.
pub fn notify_os(title: &str, message: &str) {
    #[cfg(target_os = "macos")]
    {
        let t = title.replace('"', "'");
        let m = message.replace('"', "'");
        let script = format!("display notification \"{m}\" with title \"{t}\"");
        let _ = Command::new("osascript")
            .arg("-e")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, message);
    }
}

/// Computes shallow-to-bounded directory size in bytes (capped at 50k entries).
pub fn dir_size_bytes(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > 50_000 {
                return total;
            }
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    stack.push(path);
                } else {
                    total = total.saturating_add(meta.len());
                }
            }
        }
    }
    total
}

/// Formats byte counts cleanly for disk usage displays.
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn which_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Sends SIGTERM to a detached process on Unix; no-op elsewhere.
pub fn terminate_process(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

#[cfg(unix)]
fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_pid_alive(pid: u32) -> bool {
    pid != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("storycast-launcher-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn inspect_lock_distinguishes_absent_running_and_stale() {
        let dir = temp_dir("lock");
        assert_eq!(inspect_lock(&dir), LockStatus::Absent);

        let live = ConductorLock {
            pid: std::process::id(),
            port: 9876,
            auth_token: "tok".to_owned(),
            interface: 1,
            version: "0.2.4".to_owned(),
            git_sha: "abc".to_owned(),
            workspace: "demo".to_owned(),
        };
        live.write(&dir).unwrap();
        assert_eq!(inspect_lock(&dir), LockStatus::Running(live.clone()));

        let stale = ConductorLock {
            pid: 999_999,
            ..live
        };
        stale.write(&dir).unwrap();
        assert_eq!(inspect_lock(&dir), LockStatus::Stale(stale));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_sums_and_pick_release() {
        let sums = "abc123  bm-darwin-arm64.tar.gz\ndef456 *bm-linux-x86_64.tar.gz\n";
        assert_eq!(
            parse_sha256_sums(sums, "bm-darwin-arm64.tar.gz"),
            Some("abc123".to_owned())
        );
        assert_eq!(
            parse_sha256_sums(sums, "bm-linux-x86_64.tar.gz"),
            Some("def456".to_owned())
        );
        assert_eq!(parse_sha256_sums(sums, "missing"), None);

        let releases = vec![
            serde_json::json!({
                "tag_name": "new",
                "assets": [
                    {"name": "manifest.json", "browser_download_url": "https://example/manifest.json"},
                    {"name": "SHA256SUMS", "browser_download_url": "https://example/SHA256SUMS"},
                    {"name": "bm-darwin-arm64.tar.gz", "browser_download_url": "https://example/new.tar.gz"}
                ]
            }),
            serde_json::json!({
                "tag_name": "old",
                "assets": [
                    {"name": "bm-darwin-arm64.tar.gz", "browser_download_url": "https://example/old.tar.gz"}
                ]
            }),
        ];
        let picked = pick_release(&releases, "darwin-arm64").unwrap();
        assert_eq!(picked.tag, "new");
        assert_eq!(picked.asset_name, "bm-darwin-arm64.tar.gz");
        assert_eq!(
            picked.manifest_url.as_deref(),
            Some("https://example/manifest.json")
        );
        assert_eq!(picked.sums_url.as_deref(), Some("https://example/SHA256SUMS"));

        let direct = pick_release(&releases[1..], "darwin-arm64").unwrap();
        assert!(direct.manifest_url.is_none());
        assert_eq!(
            direct.direct_url.as_deref(),
            Some("https://example/old.tar.gz")
        );
        assert!(pick_release(&releases, "linux-arm64").is_none());
    }

    #[test]
    fn retarget_join_token_rewrites_address() {
        use base64::Engine as _;
        let token = "eyJhdCI6IjEwLjAuMC4xNDozNDM4NyIsInNlY3JldCI6InMiLCJwaW4iOiJwIn0";
        let retargeted = retarget_join_token(token, "127.0.0.1:45678").unwrap();
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(retargeted)
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(value["at"], "127.0.0.1:45678");
        assert_eq!(value["secret"], "s");
        assert_eq!(value["pin"], "p");
        assert!(retarget_join_token("not-a-token", "127.0.0.1:1").is_err());
    }

    #[test]
    fn format_bytes_and_dir_size() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
        let dir = temp_dir("size");
        fs::write(dir.join("a.bin"), vec![0u8; 1024]).unwrap();
        assert_eq!(dir_size_bytes(&dir), 1024);
        let _ = fs::remove_dir_all(&dir);
    }
}
