//! Managed local SSH port-forward tunnel for remote Conductor connections.

use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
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

/// A detached SSH tunnel process that keeps running after the app quits.
#[derive(Debug, Clone, Copy)]
pub struct DetachedSshTunnel {
    pub pid: u32,
    pub port: u16,
}

/// Opens a loopback tunnel to `127.0.0.1:<remote_port>` on `ssh_host` and detaches it.
pub fn open_forward_detached(
    ssh_host: &str,
    ssh_key: Option<&str>,
    remote_port: u16,
) -> Result<DetachedSshTunnel> {
    let local_port = free_local_port()?;
    let mut cmd = Command::new("ssh");
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-o")
        .arg("ExitOnForwardFailure=yes")
        .arg("-o")
        .arg("ServerAliveInterval=15")
        .arg("-o")
        .arg("ServerAliveCountMax=3")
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawning detached ssh tunnel to {ssh_host}"))?;
    let stderr = Arc::new(Mutex::new(String::new()));
    let reader = child.stderr.take().map(|pipe| {
        let stderr = Arc::clone(&stderr);
        std::thread::spawn(move || drain_stderr(pipe, stderr))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let msg = finish_stderr(reader, &stderr);
            bail!(
                "ssh tunnel to {ssh_host} exited early ({status}){}",
                detail_suffix(&msg)
            );
        }
        if TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], local_port)),
            Duration::from_millis(200),
        )
        .is_ok()
        {
            let pid = child.id();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(DetachedSshTunnel {
                pid,
                port: local_port,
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

/// Opens a detached reverse tunnel on `ssh_host` that forwards an allocated
/// loopback port back to `127.0.0.1:<forward_port>` on this machine.
pub fn open_reverse_detached(
    ssh_host: &str,
    ssh_key: Option<&str>,
    forward_port: u16,
) -> Result<DetachedSshTunnel> {
    let mut cmd = Command::new("ssh");
    cmd.arg("-v")
        .arg("-N")
        .arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-o")
        .arg("ExitOnForwardFailure=yes")
        .arg("-o")
        .arg("ServerAliveInterval=15")
        .arg("-o")
        .arg("ServerAliveCountMax=3")
        .arg("-o")
        .arg("StrictHostKeyChecking=accept-new")
        .arg("-R")
        .arg(format!(
            "127.0.0.1:0:127.0.0.1:{forward_port}"
        ));
    if let Some(key) = ssh_key.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.arg("-i").arg(key);
    }
    cmd.arg(ssh_host)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawning reverse ssh tunnel to {ssh_host}"))?;
    let stderr = child
        .stderr
        .take()
        .context("opening reverse tunnel stderr")?;
    let (line_tx, line_rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let text = line.trim().to_owned();
                    let port = text
                        .strip_prefix("Allocated port ")
                        .and_then(|rest| rest.split_whitespace().next())
                        .and_then(|n| n.parse::<u16>().ok());
                    let done = port.is_some();
                    let _ = line_tx.send((text, port));
                    if done {
                        break;
                    }
                }
            }
        }
        let mut sink = [0u8; 512];
        while reader.read(&mut sink).map(|n| n > 0).unwrap_or(false) {}
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut lines: Vec<String> = Vec::new();
    let port = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match line_rx.recv_timeout(left) {
            Ok((_, Some(port))) => break Some(port),
            Ok((line, None)) => {
                if !line.is_empty() {
                    lines.push(line);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
        }
    };
    let Some(port) = port else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
        let msg = lines.join(" | ");
        bail!(
            "ssh reverse tunnel to {ssh_host} failed{}",
            detail_suffix(&msg)
        );
    };
    let pid = child.id();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(DetachedSshTunnel { pid, port })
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

/// A Storycast workspace folder discovered on a remote SSH host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWorkspaceEntry {
    pub name: String,
    pub title: String,
    pub dir: String,
    pub running: bool,
}

/// Lists workspace folders on `ssh_host`, diving into `base_dir` when given.
pub fn discover_remote_workspaces(
    ssh_host: &str,
    ssh_key: Option<&str>,
    base_dir: Option<&str>,
) -> Result<Vec<RemoteWorkspaceEntry>> {
    let base = base_dir
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::to_string(b).unwrap_or_else(|_| "null".to_owned()))
        .unwrap_or_else(|| "None".to_owned());
    let script = format!(
        r#"import json, os, glob, sys
base = {base}
home = os.path.expanduser('~')
def expand(p):
    return os.path.expanduser(p)
def has_ws(d):
    if not os.path.isdir(d):
        return False
    if os.path.isfile(os.path.join(d, 'settings.json')):
        return True
    return bool(glob.glob(os.path.join(d, '*.storycast')))
def read_title(d, name):
    for f in sorted(glob.glob(os.path.join(d, '*.storycast'))):
        try:
            with open(f) as fh:
                t = json.load(fh).get('title')
            if t:
                return str(t)
        except Exception:
            pass
    sp = os.path.join(d, 'settings.json')
    if os.path.isfile(sp):
        try:
            with open(sp) as fh:
                data = json.load(fh)
            if isinstance(data, dict):
                t = data.get('title') or data.get('name')
                if t:
                    return str(t)
        except Exception:
            pass
    return name
def is_running(d):
    lp = os.path.join(d, '.conductor.lock')
    if not os.path.isfile(lp):
        return False
    try:
        with open(lp) as fh:
            pid = int(json.load(fh).get('pid', 0))
        if pid <= 0:
            return False
        os.kill(pid, 0)
        return True
    except Exception:
        return False
candidates = []
if base:
    b = expand(base)
    if has_ws(b):
        candidates.append(b)
    elif os.path.isdir(b):
        for sub in sorted(os.listdir(b)):
            p = os.path.join(b, sub)
            if has_ws(p):
                candidates.append(p)
    else:
        print('remote folder not found: ' + b, file=sys.stderr)
        sys.exit(2)
else:
    for root in [os.path.join(home, '.storycast', 'workspaces'), os.path.join(home, 'workspaces')]:
        if has_ws(root):
            candidates.append(root)
        if os.path.isdir(root):
            for sub in sorted(os.listdir(root)):
                p = os.path.join(root, sub)
                if has_ws(p):
                    candidates.append(p)
seen = set()
for d in candidates:
    d = os.path.abspath(d)
    if d in seen:
        continue
    seen.add(d)
    name = os.path.basename(d)
    print(json.dumps({{'name': name, 'title': read_title(d, name), 'dir': d, 'running': is_running(d)}}))
"#
    );
    let out = run_remote_python(ssh_host, ssh_key, &script)?;
    Ok(parse_discover_output(&out))
}

/// Result of ensuring a remote Conductor is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartRemoteOutcome {
    Started { port: u16, token: String },
    BmMissing,
}

/// Ensures the remote Conductor for `workspace_dir` is running.
/// Never downloads `bm`; reports [`StartRemoteOutcome::BmMissing`] when it is absent.
pub fn ensure_remote_conductor(
    ssh_host: &str,
    ssh_key: Option<&str>,
    workspace_dir: &str,
) -> Result<StartRemoteOutcome> {
    let script = build_ensure_script(workspace_dir);
    let out = run_remote_python(ssh_host, ssh_key, &script)?;
    parse_ensure_output(&out)
}

/// Downloads the newest GitHub Release `bm` onto `ssh_host` at `~/.local/bin/bm`.
pub fn install_remote_bm(
    ssh_host: &str,
    ssh_key: Option<&str>,
    release_repo: &str,
) -> Result<String> {
    let script = build_install_script(release_repo);
    let out = run_remote_python(ssh_host, ssh_key, &script)?;
    parse_install_output(&out)
}

/// Reads the remote `.conductor.lock` without starting or downloading anything.
pub fn check_remote_conductor(
    ssh_host: &str,
    ssh_key: Option<&str>,
    workspace_dir: &str,
) -> Result<Option<(u16, String)>> {
    let script = build_check_script(workspace_dir);
    let out = run_remote_python(ssh_host, ssh_key, &script)?;
    Ok(parse_check_output(&out))
}

fn build_check_script(workspace_dir: &str) -> String {
    let ws = serde_json::to_string(workspace_dir.trim()).unwrap_or_else(|_| "\"\"".to_owned());
    r#"import json, os, sys
ws = os.path.expanduser(__WS__)
lock = os.path.join(ws, '.conductor.lock')
try:
    with open(lock) as fh:
        lk = json.load(fh)
    pid = int(lk.get('pid', 0))
    port = lk.get('port')
    token = lk.get('auth_token')
    if pid <= 0 or not port or not token:
        sys.exit(0)
    os.kill(pid, 0)
except Exception:
    sys.exit(0)
print('PORT=' + str(port))
print('TOKEN=' + str(token))
"#
    .replace("__WS__", &ws)
}

fn build_ensure_script(workspace_dir: &str) -> String {
    let ws = serde_json::to_string(workspace_dir.trim()).unwrap_or_else(|_| "\"\"".to_owned());
    r#"import json, os, sys, time, shutil, subprocess, shlex
ws = os.path.expanduser(__WS__)
lock = os.path.join(ws, '.conductor.lock')
def read_lock():
    try:
        with open(lock) as fh:
            return json.load(fh)
    except Exception:
        return None
def alive(pid):
    try:
        pid = int(pid)
        if pid <= 0:
            return False
        os.kill(pid, 0)
        return True
    except Exception:
        return False
lk = read_lock()
if lk and lk.get('port') and lk.get('auth_token') and alive(lk.get('pid', 0)):
    print('PORT=' + str(lk['port']))
    print('TOKEN=' + str(lk['auth_token']))
    sys.exit(0)
try:
    os.remove(lock)
except OSError:
    pass
home = os.path.expanduser('~')
prefix = [
    os.path.join(home, '.local', 'bin'),
    os.path.join(home, '.bm', 'bin'),
    os.path.join(home, '.cargo', 'bin'),
    '/opt/homebrew/bin',
    '/usr/local/bin',
]
env = dict(os.environ)
env['PATH'] = ':'.join(prefix) + ':' + env.get('PATH', '')
bm = shutil.which('bm', path=env['PATH'])
if not bm:
    print('BM_MISSING')
    sys.exit(0)
ws_abs = os.path.abspath(ws)
parent = os.path.dirname(ws_abs)
if os.path.basename(parent) == 'workspaces':
    root = os.path.dirname(parent)
else:
    root = os.path.join(home, '.storycast')
safe = ''.join(c if (c.isalnum() or c in '-_.') else '-' for c in (os.path.basename(ws_abs) or 'workspace'))
log = '/tmp/bm-conductor-' + safe + '.log'
cmd = 'nohup ' + shlex.quote(bm) + ' --home ' + shlex.quote(root) + ' --root ' + shlex.quote(root) + ' conductor --workspace ' + shlex.quote(ws_abs) + ' --bind 127.0.0.1:0 > ' + shlex.quote(log) + ' 2>&1 </dev/null &'
subprocess.Popen(['sh', '-c', cmd], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
deadline = time.time() + 10.0
while time.time() < deadline:
    lk = read_lock()
    if lk and lk.get('port') and lk.get('auth_token'):
        print('PORT=' + str(lk['port']))
        print('TOKEN=' + str(lk['auth_token']))
        sys.exit(0)
    time.sleep(0.25)
print('conductor did not start; log tail:', file=sys.stderr)
try:
    with open(log) as fh:
        print('\n'.join(fh.read().splitlines()[-20:]), file=sys.stderr)
except Exception:
    pass
sys.exit(4)
"#
    .replace("__WS__", &ws)
}

fn build_install_script(release_repo: &str) -> String {
    let repo = serde_json::to_string(release_repo.trim()).unwrap_or_else(|_| "\"\"".to_owned());
    r#"import json, os, sys, shutil, platform, tempfile, tarfile, hashlib, urllib.request
home = os.path.expanduser('~')
release_repo = __REPO__
def http_get(url, timeout):
    req = urllib.request.Request(url, headers={'User-Agent': 'storycast-app', 'Accept': 'application/vnd.github+json'})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()
def download(url, dest):
    req = urllib.request.Request(url, headers={'User-Agent': 'storycast-app'})
    with urllib.request.urlopen(req, timeout=120) as resp, open(dest, 'wb') as fh:
        shutil.copyfileobj(resp, fh)
def sha256_of(path):
    h = hashlib.sha256()
    with open(path, 'rb') as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()
def normalize_target():
    sysname = platform.system()
    mach = platform.machine().lower()
    if sysname == 'Linux':
        if mach in ('aarch64', 'arm64'):
            return 'linux-arm64'
        if mach in ('x86_64', 'amd64'):
            return 'linux-x86_64'
    elif sysname == 'Darwin':
        if mach in ('arm64', 'aarch64'):
            return 'darwin-arm64'
        if mach == 'x86_64':
            return 'darwin-x86_64'
    return None
def extract_bm(tar_path, dest_dir):
    os.makedirs(dest_dir, exist_ok=True)
    member = None
    with tarfile.open(tar_path, 'r:*') as tf:
        for m in tf.getmembers():
            if m.isfile() and os.path.basename(m.name) == 'bm':
                member = m
                break
        if member is None:
            raise RuntimeError('archive does not contain bm')
        src = tf.extractfile(member)
        dest = os.path.join(dest_dir, 'bm')
        with open(dest, 'wb') as out:
            shutil.copyfileobj(src, out)
    os.chmod(dest, 0o755)
    return dest
def bootstrap_bm(repo):
    target = normalize_target()
    if not target:
        raise RuntimeError('unsupported platform ' + platform.system() + '/' + platform.machine() + ' for ' + repo)
    api = 'https://api.github.com/repos/' + repo + '/releases?per_page=10'
    releases = json.loads(http_get(api, 30).decode('utf-8'))
    if not isinstance(releases, list):
        raise RuntimeError('unexpected GitHub releases response for ' + repo)
    chosen = None
    direct = None
    chosen_tag = ''
    for rel in releases:
        assets = rel.get('assets') or []
        manifest_asset = None
        direct_asset = None
        for asset in assets:
            if asset.get('name') == 'manifest.json':
                manifest_asset = asset
            elif asset.get('name') == 'bm-' + target + '.tar.gz':
                direct_asset = asset
        if manifest_asset is not None:
            chosen = manifest_asset
            direct = None
            chosen_tag = str(rel.get('tag_name') or '')
            break
        if direct_asset is not None:
            chosen = None
            direct = direct_asset
            chosen_tag = str(rel.get('tag_name') or '')
            break
    if chosen is None and direct is None:
        raise RuntimeError('no GitHub release asset for ' + target + ' in ' + repo)
    dest_dir = os.path.join(home, '.local', 'bin')
    fd, tmp_path = tempfile.mkstemp(prefix='bm-bootstrap-', suffix='.tar.gz')
    os.close(fd)
    try:
        if chosen is not None:
            manifest = json.loads(http_get(chosen.get('browser_download_url'), 30).decode('utf-8'))
            entry = (manifest.get('assets') or {}).get(target)
            if not entry or not entry.get('url'):
                raise RuntimeError('manifest for ' + target + ' missing in ' + repo)
            download(entry['url'], tmp_path)
            expected = str(entry.get('sha256') or '').lower()
            actual = sha256_of(tmp_path)
            if not expected or actual != expected:
                raise RuntimeError('sha256 mismatch for ' + target + ' from ' + repo + ': expected ' + expected + ', got ' + actual)
        else:
            download(direct.get('browser_download_url'), tmp_path)
        return extract_bm(tmp_path, dest_dir), target, chosen_tag
    finally:
        try:
            os.remove(tmp_path)
        except OSError:
            pass
try:
    dest, target, tag = bootstrap_bm(release_repo)
except Exception as exc:
    print('bm bootstrap failed: ' + str(exc), file=sys.stderr)
    sys.exit(3)
disp = dest
if disp.startswith(home):
    disp = '~' + disp[len(home):]
print('TAG=' + tag)
print('TARGET=' + target)
print('PATH=' + disp)
"#
    .replace("__REPO__", &repo)
}

fn run_remote_python(ssh_host: &str, ssh_key: Option<&str>, script: &str) -> Result<String> {
    let mut cmd = Command::new("ssh");
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("ConnectTimeout=6")
        .arg("-o")
        .arg("StrictHostKeyChecking=accept-new");
    if let Some(key) = ssh_key.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.arg("-i").arg(key);
    }
    cmd.arg(ssh_host)
        .arg("python3")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawning ssh to {ssh_host}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .with_context(|| format!("sending script to {ssh_host}"))?;
    }
    let out = child
        .wait_with_output()
        .with_context(|| format!("waiting for ssh to {ssh_host}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.trim();
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        };
        bail!("remote command on {ssh_host} failed ({}){suffix}", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn parse_discover_output(text: &str) -> Vec<RemoteWorkspaceEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(dir) = value.get("dir").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = value
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(dir)
            .to_owned();
        let title = value
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(&name)
            .to_owned();
        let running = value
            .get("running")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        entries.push(RemoteWorkspaceEntry {
            name,
            title,
            dir: dir.to_owned(),
            running,
        });
    }
    entries
}

fn parse_check_output(text: &str) -> Option<(u16, String)> {
    let mut port = None;
    let mut token = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("PORT=") {
            port = rest.trim().parse::<u16>().ok();
        } else if let Some(rest) = line.strip_prefix("TOKEN=") {
            let value = rest.trim();
            if !value.is_empty() {
                token = Some(value.to_owned());
            }
        }
    }
    Some((port?, token?))
}

fn parse_ensure_output(text: &str) -> Result<StartRemoteOutcome> {
    if text.lines().any(|line| line.trim() == "BM_MISSING") {
        return Ok(StartRemoteOutcome::BmMissing);
    }
    let mut port = None;
    let mut token = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("PORT=") {
            port = rest.trim().parse::<u16>().ok();
        } else if let Some(rest) = line.strip_prefix("TOKEN=") {
            token = Some(rest.trim().to_owned());
        }
    }
    let port = port.context("remote conductor output did not include a valid PORT")?;
    let token = token
        .filter(|t| !t.is_empty())
        .context("remote conductor output did not include a TOKEN")?;
    Ok(StartRemoteOutcome::Started { port, token })
}

fn parse_install_output(text: &str) -> Result<String> {
    let mut tag = None;
    let mut target = None;
    let mut path = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("TAG=") {
            tag = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("TARGET=") {
            target = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("PATH=") {
            path = Some(rest.trim().to_owned());
        }
    }
    let tag = tag
        .filter(|t| !t.is_empty())
        .context("remote bm install output did not include a TAG")?;
    let target = target
        .filter(|t| !t.is_empty())
        .context("remote bm install output did not include a TARGET")?;
    let path = path
        .filter(|p| !p.is_empty())
        .context("remote bm install output did not include a PATH")?;
    Ok(format!("installed {tag} ({target}) -> {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_discover_output() {
        let text = "\
{\"name\": \"demo\", \"title\": \"Demo Book\", \"dir\": \"/home/u/.storycast/workspaces/demo\", \"running\": true}
{\"name\": \"gpu\", \"title\": \"GPU\", \"dir\": \"/home/u/.storycast/workspaces/gpu\", \"running\": false}
shell noise line
";
        let entries = parse_discover_output(text);
        assert_eq!(
            entries,
            vec![
                RemoteWorkspaceEntry {
                    name: "demo".to_owned(),
                    title: "Demo Book".to_owned(),
                    dir: "/home/u/.storycast/workspaces/demo".to_owned(),
                    running: true,
                },
                RemoteWorkspaceEntry {
                    name: "gpu".to_owned(),
                    title: "GPU".to_owned(),
                    dir: "/home/u/.storycast/workspaces/gpu".to_owned(),
                    running: false,
                },
            ]
        );
    }

    #[test]
    fn parses_ensure_output() {
        assert_eq!(
            parse_ensure_output("PORT=51234\nTOKEN=abc=def\n").unwrap(),
            StartRemoteOutcome::Started {
                port: 51234,
                token: "abc=def".to_owned(),
            }
        );
        assert_eq!(
            parse_ensure_output("BM_MISSING\n").unwrap(),
            StartRemoteOutcome::BmMissing
        );

        assert!(parse_ensure_output("TOKEN=abc").is_err());
        assert!(parse_ensure_output("PORT=51234").is_err());
    }

    #[test]
    fn parses_install_output() {
        let out = "TAG=dev-4ad5cac\nTARGET=linux-arm64\nPATH=~/.local/bin/bm\n";
        assert_eq!(
            parse_install_output(out).unwrap(),
            "installed dev-4ad5cac (linux-arm64) -> ~/.local/bin/bm"
        );
        assert!(parse_install_output("TAG=dev\nTARGET=linux-arm64").is_err());
    }

    #[test]
    fn parses_check_output() {
        assert_eq!(
            parse_check_output("PORT=51234\nTOKEN=abc=def\n"),
            Some((51234, "abc=def".to_owned()))
        );
        assert_eq!(parse_check_output(""), None);
        assert_eq!(parse_check_output("NONE\n"), None);
        assert_eq!(parse_check_output("PORT=51234\n"), None);
        assert_eq!(parse_check_output("TOKEN=abc\n"), None);
        assert_eq!(parse_check_output("PORT=bad\nTOKEN=abc\n"), None);
    }

    #[test]
    fn check_script_compiles_as_python() {
        let script = build_check_script("/home/u/.storycast/workspaces/demo");
        assert!(script.contains("/home/u/.storycast/workspaces/demo"));
        assert!(script.contains(".conductor.lock"));
        assert_python_syntax(&script);
        assert!(script.contains("sys.exit(0)"));
        assert!(!script.contains("subprocess"));
        assert!(!script.contains("os.remove"));
    }

    #[test]
    fn ensure_script_compiles_as_python() {
        let script = build_ensure_script("/home/u/.storycast/workspaces/demo");
        assert!(script.contains("/home/u/.storycast/workspaces/demo"));
        assert!(script.contains("BM_MISSING"));
        assert!(!script.contains("bootstrap_bm"));
        assert_python_syntax(&script);
    }

    #[test]
    fn install_script_compiles_as_python() {
        let script = build_install_script("lhuthng/storycast");
        assert!(script.contains("\"lhuthng/storycast\""));
        assert!(script.contains("manifest.json"));
        assert!(script.contains("sha256"));
        assert!(script.contains("os.chmod(dest, 0o755)"));
        assert_python_syntax(&script);
    }

    fn assert_python_syntax(script: &str) {
        let mut child = match Command::new("python3")
            .arg("-c")
            .arg("import ast,sys; ast.parse(sys.stdin.read())")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => panic!("spawning python3: {e}"),
        };
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(script.as_bytes()).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "python syntax error: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
