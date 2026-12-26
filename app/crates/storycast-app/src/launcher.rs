//! Local Inductor process launcher, lock-file inspection, and external editor helper.

use crate::app_config::ExternalEditor;
use anyhow::{bail, Context, Result};
use bm_protocol::InductorLock;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Result of checking a workspace's `.inductor.lock` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockStatus {
    /// No `.inductor.lock` exists.
    Absent,
    /// Lock exists and its PID appears alive.
    Running(InductorLock),
    /// Lock exists but its PID is no longer alive.
    Stale(InductorLock),
}

/// Reads `.inductor.lock` and checks whether the recorded PID is still alive.
pub fn inspect_lock(workspace_dir: &Path) -> LockStatus {
    let Ok(lock) = InductorLock::read(workspace_dir) else {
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

/// Spawns a detached local `bm inductor` process for `workspace_dir`.
pub fn spawn_local_inductor(
    bm_bin: &Path,
    store_dir: &Path,
    workspace_dir: &Path,
) -> Result<Child> {
    if let LockStatus::Stale(_) = inspect_lock(workspace_dir) {
        InductorLock::remove(workspace_dir);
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
    // Detach into its own process group so quitting/Ctrl-C on the app leaves Inductor running.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("spawning {} inductor", bm_bin.display()))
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

/// Tests whether `host` is reachable over non-interactive SSH (`ConnectTimeout=5`).
pub fn test_ssh_host(host: &str, identity_file: Option<&str>) -> Result<String> {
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
        cmd.args(["-i", key]);
    }
    let out = cmd
        .args([host, "uname -sm"])
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("running ssh to {host}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        bail!("{}", if err.is_empty() { "unreachable".to_owned() } else { err })
    }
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

        let live = InductorLock {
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

        let stale = InductorLock {
            pid: 999_999,
            ..live
        };
        stale.write(&dir).unwrap();
        assert_eq!(inspect_lock(&dir), LockStatus::Stale(stale));
        let _ = fs::remove_dir_all(&dir);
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
