//! `bm worker provision <user@host>`: install and start a worker on a remote
//! host over SSH, from a GitHub release or (dev builds only) a remote build.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::join::JoinToken;

/// What `bm worker provision` was asked to do.
#[derive(Debug, Clone)]
pub struct ProvisionOptions {
    /// The remote host, as `user@host`.
    pub host: String,
    /// What the conductor calls this worker; defaults to the remote hostname.
    pub name: Option<String>,
    /// The conductor address the worker joins; defaults to the token's address.
    pub at: Option<String>,
    /// The remote directory; defaults to `~/bm-worker`.
    pub dir: String,
    /// The GitHub repository that publishes releases.
    pub repo: String,
    /// Install or restart a user service.
    pub service: bool,
    /// Optional SSH private key path (`-i <path>`).
    pub identity_file: Option<String>,
    /// The local root that holds `conductor.json` and `join-secret`.
    pub root: PathBuf,
}

/// Provisions a worker on `options.host` and says what was done.
pub fn provision(options: &ProvisionOptions) -> Result<String> {
    let local = JoinToken::from_root(&options.root)?;
    provision_with_token(options, &local)
}

/// Provisions a worker on `options.host` using an explicit `JoinToken` (used by
/// the persistent `bm conductor` control server without needing `conductor.json`).
pub fn provision_with_token(options: &ProvisionOptions, local: &JoinToken) -> Result<String> {
    let mut noop = |_step: &str| {};
    provision_with_token_progress(options, local, &mut noop)
}

/// Same as `provision_with_token`, emitting a human-readable message as each SSH step begins.
pub fn provision_with_token_progress(
    options: &ProvisionOptions,
    local: &JoinToken,
    on_step: &mut dyn FnMut(&str),
) -> Result<String> {
    let at = options.at.clone().unwrap_or(local.at.clone());
    let token = JoinToken::new(
        &at,
        &local.secret,
        &local.pin,
        &crate::build_info::release_tag().unwrap_or_default(),
        &options.repo,
    );
    let key = options.identity_file.as_deref();
    on_step(&format!("Connecting to {} (uname -sm)…", options.host));
    let uname = ssh(&options.host, key, "uname -sm", None)?;
    let target = parse_uname(&uname)
        .with_context(|| format!("the remote host answered uname {uname:?}"))?;
    if target.starts_with("windows") {
        bail!("provision over SSH supports macOS and Linux hosts, not {target}");
    }
    let name = match &options.name {
        Some(name) => name.clone(),
        None => {
            on_step(&format!("Reading hostname from {}…", options.host));
            ssh(&options.host, key, "hostname", None)?
                .trim()
                .split('.')
                .next()
                .unwrap_or("worker")
                .to_owned()
        }
    };
    let dir = options.dir.clone();
    let tag = crate::build_info::release_tag();
    let mut how = None;
    let mut candidates: Vec<String> = Vec::new();
    if let Some(tag) = &tag {
        candidates.push(tag.clone());
    }
    if !local.tag.is_empty() && !candidates.contains(&local.tag) {
        candidates.push(local.tag.clone());
    }
    for candidate in &candidates {
        let base = format!(
            "https://github.com/{}/releases/download/{candidate}",
            options.repo
        );
        let asset = format!("bm-{target}.tar.gz");
        on_step(&format!("Checking release {candidate} ({asset})…"));
        if asset_exists(&format!("{base}/{asset}")) {
            on_step(&format!("Downloading {asset} on {}…", options.host));
            let script = release_script(&base, target, &dir);
            ssh(&options.host, key, &script, None)?;
            how = Some(format!("release {candidate}"));
            break;
        }
    }
    if how.is_none() {
        let dest = remote_dir(&dir);
        let want_prefix = format!("bm {} (", crate::build_info::VERSION);
        let existing = ssh(
            &options.host,
            key,
            &format!("if [ -x {dest}/bm ]; then {dest}/bm --version 2>/dev/null || true; fi"),
            None,
        )
        .unwrap_or_default();
        if existing.trim().starts_with(&want_prefix) {
            on_step(&format!("Using existing bm in {dir}…"));
            how = Some("existing binary".to_owned());
        } else {
            remote_build(&options.host, key, &dir, tag.as_deref(), target, on_step)?;
            how = Some("remote build".to_owned());
        }
    }
    on_step(&format!("Pushing join credentials to {} ({dir})…", options.host));
    push_files(&options.host, key, &dir, &token)?;
    on_step(&format!("Starting @{name} on {}…", options.host));
    start_worker(&options.host, key, &dir, &name, &at, &token.pin, target, options.service)?;
    Ok(format!(
        "provisioned {name} on {} ({target}) by {} in {dir}",
        options.host,
        how.unwrap_or_else(|| "?".to_owned())
    ))
}

/// Maps `uname -sm` to a normalized release target.
pub fn parse_uname(text: &str) -> Option<&'static str> {
    let mut parts = text.split_whitespace();
    let os = parts.next()?;
    let arch = parts.next()?;
    match (os, arch) {
        ("Linux", "x86_64") => Some("linux-x86_64"),
        ("Linux", "aarch64") | ("Linux", "arm64") => Some("linux-arm64"),
        ("Darwin", "arm64") => Some("darwin-arm64"),
        ("Darwin", "x86_64") => Some("darwin-x86_64"),
        _ => None,
    }
}

/// The remote directory as a shell word that still expands `~/`.
fn remote_dir(dir: &str) -> String {
    match dir.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", shell_quote(rest)),
        None => shell_quote(dir),
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn ssh_cmd(host: &str, identity_file: Option<&str>, script: &str) -> Command {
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
    if let Some(key) = identity_file.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.args(["-i", key]);
    }
    cmd.args([host, script]);
    cmd
}

fn ssh(host: &str, identity_file: Option<&str>, script: &str, input: Option<&[u8]>) -> Result<String> {
    let mut child = ssh_cmd(host, identity_file, script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting ssh to {host}"))?;
    if let Some(bytes) = input {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(bytes)?;
        }
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!(
            "ssh {host} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn asset_exists(url: &str) -> bool {
    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
    else {
        return false;
    };
    client
        .head(url)
        .send()
        .is_ok_and(|response| response.status().is_success())
}

/// The remote script that downloads, verifies and installs a release binary.
pub(crate) fn release_script(base: &str, target: &str, dir: &str) -> String {
    let asset = format!("bm-{target}.tar.gz");
    let dest = remote_dir(dir);
    format!(
        "set -eu\n\
         mkdir -p {dest}\n\
         tmp=$(mktemp -d)\n\
         cd \"$tmp\"\n\
         curl -fsSL -o {asset} {base}/{asset}\n\
         curl -fsSL -o SHA256SUMS {base}/SHA256SUMS\n\
         grep -E '  {asset}$' SHA256SUMS > sum\n\
         (sha256sum -c sum 2>/dev/null || shasum -a 256 -c sum)\n\
         tar -xzf {asset}\n\
         install -m 755 bm {dest}/bm\n\
         rm -rf \"$tmp\"\n"
    )
}

#[cfg(any(debug_assertions, feature = "dev-provision"))]
fn remote_build(
    host: &str,
    identity_file: Option<&str>,
    dir: &str,
    tag: Option<&str>,
    target: &str,
    on_step: &mut dyn FnMut(&str),
) -> Result<()> {
    on_step(&format!("Checking cargo/tar on {host}…"));
    let checked = ssh_cmd(
        host,
        identity_file,
        "PATH=\"$HOME/.cargo/bin:$PATH\" command -v cargo >/dev/null 2>&1 && command -v tar >/dev/null 2>&1",
    )
    .status();
    if !checked.is_ok_and(|status| status.success()) {
        bail!(
            "no release asset for {} on {target} and the remote host has no cargo/tar; push a dev-* tag to publish one",
            tag.unwrap_or("this dev build")
        );
    }
    let dest = remote_dir(dir);
    let src = format!("{dest}/src");
    on_step(&format!("Uploading backend source to {host} ({dir}/src)…"));
    let script = format!("set -eu\nmkdir -p {src}\ntar -xzf - -C {src}");
    let mut child = ssh_cmd(host, identity_file, &script)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting ssh to {host}"))?;
    let pack = if let Some(stdin) = child.stdin.take() {
        let backend = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .context("finding the backend directory")?
            .to_path_buf();
        pack_backend(&backend, stdin)
    } else {
        Ok(())
    };
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!(
            "streaming the backend to {host} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    pack?;
    on_step(&format!("Writing config.default.json on {host}…"));
    let default_cfg = bm_protocol::DEFAULT_CONFIG_JSON;
    let write_cfg = format!("set -eu\ncat > {dest}/config.default.json <<'BM_DEFAULT_CFG'\n{default_cfg}\nBM_DEFAULT_CFG\n");
    ssh(host, identity_file, &write_cfg, None)?;
    on_step(&format!("Building bm (release) on {host}…"));
    let build = format!(
        "set -eu\nexport PATH=\"$HOME/.cargo/bin:$PATH\"\ncd {src}\ncargo build --release --bin bm >&2\ninstall -m 755 target/release/bm {dest}/bm"
    );
    ssh(host, identity_file, &build, None)?;
    Ok(())
}

#[cfg(not(any(debug_assertions, feature = "dev-provision")))]
fn remote_build(
    _host: &str,
    _identity_file: Option<&str>,
    _dir: &str,
    tag: Option<&str>,
    target: &str,
    _on_step: &mut dyn FnMut(&str),
) -> Result<()> {
    bail!(
        "no release asset for {} on {target}; this production build cannot build the worker remotely",
        tag.unwrap_or("this dev build")
    );
}

/// Writes the backend tree into a gzip tar stream, leaving out build output.
#[cfg(any(debug_assertions, feature = "dev-provision"))]
fn pack_backend(backend: &std::path::Path, writer: impl Write + Send + 'static) -> Result<()> {
    let encoder = flate2::write::GzEncoder::new(writer, flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    builder.follow_symlinks(false);
    add_tree(&mut builder, backend, std::path::Path::new(""))?;
    builder.into_inner()?.finish()?;
    Ok(())
}

#[cfg(any(debug_assertions, feature = "dev-provision"))]
fn add_tree(builder: &mut tar::Builder<impl Write>, root: &std::path::Path, rel: &std::path::Path) -> Result<()> {
    let dir = root.join(rel);
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        let child = rel.join(&name);
        let path = root.join(&child);
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            builder.append_dir(&child, &path)?;
            add_tree(builder, root, &child)?;
        } else if meta.is_file() {
            builder.append_path_with_name(&path, &child)?;
        }
    }
    Ok(())
}

fn push_files(host: &str, identity_file: Option<&str>, dir: &str, token: &JoinToken) -> Result<()> {
    let dest = remote_dir(dir);
    let info = serde_json::to_string_pretty(&serde_json::json!({
        "address": token.at,
        "tls_pin": token.pin,
    }))?;
    let script = format!(
        "set -eu\nmkdir -p {dest}\ncat > {dest}/conductor.json <<'BM_JSON'\n{info}\nBM_JSON\numask 077\ncat > {dest}/join-secret <<'BM_SECRET'\n{}\nBM_SECRET\n",
        token.secret
    );
    ssh(host, identity_file, &script, None)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn start_worker(
    host: &str,
    identity_file: Option<&str>,
    dir: &str,
    name: &str,
    at: &str,
    pin: &str,
    target: &str,
    service: bool,
) -> Result<()> {
    let dest = remote_dir(dir);
    let raw_args = [
        "--root".to_owned(),
        dest.clone(),
        "worker".to_owned(),
        "--at".to_owned(),
        at.to_owned(),
        "--name".to_owned(),
        name.to_owned(),
        "--secret-file".to_owned(),
        format!("{dest}/join-secret"),
        "--pin".to_owned(),
        pin.to_owned(),
    ];
    let shell_args = [
        "--root".to_owned(),
        dest.clone(),
        "worker".to_owned(),
        "--at".to_owned(),
        shell_quote(at),
        "--name".to_owned(),
        shell_quote(name),
        "--secret-file".to_owned(),
        format!("{dest}/join-secret"),
        "--pin".to_owned(),
        shell_quote(pin),
    ]
    .join(" ");
    let script = if service {
        service_script(&dest, &shell_args, &raw_args, target)
    } else {
        format!(
            "set -eu\n\
             cd {dest}\n\
             if [ -f {dest}/worker.pid ]; then\n\
               old=$(cat {dest}/worker.pid 2>/dev/null || true)\n\
               if [ -n \"$old\" ]; then kill \"$old\" 2>/dev/null || true; fi\n\
             fi\n\
             if [ -z \"${{BM_TTS_BIN:-}}\" ]; then\n\
               if [ -x {dest}/engines/chatterbox/bm-tts ]; then export BM_TTS_BIN={dest}/engines/chatterbox/bm-tts;\n\
               elif [ -x {dest}/.bm/bin/bm-tts ]; then export BM_TTS_BIN={dest}/.bm/bin/bm-tts; fi\n\
             fi\n\
             if [ -d {dest}/engines/chatterbox ]; then\n\
               export LD_LIBRARY_PATH={dest}/engines/chatterbox:${{LD_LIBRARY_PATH:-}}\n\
             fi\n\
             if [ ! -d {dest}/origins/engines ] && [ -d {dest}/engines ]; then\n\
               nohup ./bm --origins {dest} {shell_args} > worker.log 2>&1 < /dev/null &\n\
             else\n\
               nohup ./bm {shell_args} > worker.log 2>&1 < /dev/null &\n\
             fi\n\
             echo $! > {dest}/worker.pid\n"
        )
    };
    ssh(host, identity_file, &script, None)?;
    Ok(())
}

fn service_script(dest: &str, shell_args: &str, raw_args: &[String], target: &str) -> String {
    let line = format!("ExecStart={dest}/bm {shell_args}");
    if target.starts_with("darwin") {
        let program = format!(
            "<string>{dest}/bm</string>{}",
            raw_args
                .iter()
                .map(|arg| format!("<string>{}</string>", xml_escape(arg)))
                .collect::<Vec<_>>()
                .join("")
        );
        format!(
            "set -eu\n\
             mkdir -p \"$HOME/Library/LaunchAgents\"\n\
             cat > \"$HOME/Library/LaunchAgents/com.storycast.bm-worker.plist\" <<'BM_PLIST'\n\
             <?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n\
             <key>Label</key><string>com.storycast.bm-worker</string>\n\
             <key>ProgramArguments</key><array>{program}</array>\n\
             <key>RunAtLoad</key><true/>\n\
             <key>KeepAlive</key><true/>\n\
             <key>WorkingDirectory</key><string>{dest}</string>\n\
             <key>StandardOutPath</key><string>{dest}/worker.log</string>\n\
             <key>StandardErrorPath</key><string>{dest}/worker.log</string>\n\
             </dict></plist>\n\
             BM_PLIST\n\
             launchctl unload \"$HOME/Library/LaunchAgents/com.storycast.bm-worker.plist\" 2>/dev/null || true\n\
             launchctl load -w \"$HOME/Library/LaunchAgents/com.storycast.bm-worker.plist\"\n"
        )
    } else {
        format!(
            "set -eu\n\
             mkdir -p \"$HOME/.config/systemd/user\"\n\
             cat > \"$HOME/.config/systemd/user/bm-worker.service\" <<'BM_UNIT'\n\
             [Unit]\n\
             Description=Storycast worker\n\
             After=network-online.target\n\
             \n\
             [Service]\n\
             WorkingDirectory={dest}\n\
             {line}\n\
             Restart=always\n\
             RestartSec=5\n\
             \n\
             [Install]\n\
             WantedBy=default.target\n\
             BM_UNIT\n\
             systemctl --user daemon-reload\n\
             systemctl --user enable --now bm-worker.service\n\
             loginctl enable-linger \"$USER\" 2>/dev/null || true\n"
        )
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests;
