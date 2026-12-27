use super::*;

const LINUX_ARM64_VPS: &str = "\
host=vps-arm
uname=Linux aarch64
cpus=4
ram_bytes=8321499136
disk_free_bytes=42949672960
disk_total_bytes=85899345920
gpu=
tool_bm=
tool_bm-tts=/home/ubuntu/.local/bin/bm-tts
tool_ffmpeg=/usr/bin/ffmpeg
tool_sox=
tool_curl=/usr/bin/curl
tool_python3=/usr/bin/python3
tool_uv=
tool_git=/usr/bin/git
tool_tailscale=
";

const DEBIAN_LOW_DISK: &str = "\
host=debian-box
uname=Linux x86_64
cpus=8
ram_bytes=16777216000
disk_free_bytes=5368709120
disk_total_bytes=42949672960
gpu=NVIDIA GeForce RTX 4090
tool_bm=/usr/local/bin/bm
tool_bm-tts=
tool_ffmpeg=/usr/bin/ffmpeg
tool_sox=
tool_curl=/usr/bin/curl
tool_python3=/usr/bin/python3
tool_uv=/home/u/.local/bin/uv
tool_git=/usr/bin/git
tool_tailscale=/usr/bin/tailscale
";

const MACOS_OUTPUT: &str = "\
host=MacBook-Pro.local
uname=Darwin arm64
cpus=10
ram_bytes=34359738368
disk_free_bytes=322122547200
disk_total_bytes=1001448124416
gpu=
tool_bm=/opt/homebrew/bin/bm
tool_bm-tts=/opt/homebrew/bin/bm-tts
tool_ffmpeg=/opt/homebrew/bin/ffmpeg
tool_sox=/opt/homebrew/bin/sox
tool_curl=/usr/bin/curl
tool_python3=/opt/homebrew/bin/python3
tool_uv=/opt/homebrew/bin/uv
tool_git=/usr/bin/git
tool_tailscale=/Applications/Tailscale.app/Contents/MacOS/Tailscale
";

#[test]
fn parses_linux_arm64_vps_output() {
    let probe = parse_probe_output("", LINUX_ARM64_VPS).unwrap();
    assert_eq!(probe.host, "vps-arm");
    assert_eq!(probe.os, "linux");
    assert_eq!(probe.target, "linux-arm64");
    assert_eq!(probe.cpus, 4);
    assert_eq!(probe.ram_bytes, 8_321_499_136);
    assert_eq!(probe.disk_free_bytes, 42_949_672_960);
    assert_eq!(probe.disk_total_bytes, 85_899_345_920);
    assert_eq!(probe.gpu, None);
    assert_eq!(
        probe.tools.get("bm-tts").and_then(Option::as_deref),
        Some("/home/ubuntu/.local/bin/bm-tts")
    );
    assert_eq!(probe.tools.get("bm"), Some(&None));
    assert_eq!(probe.missing_conductor, ["bm"]);
    assert_eq!(probe.missing_worker, ["bm"]);
    assert!(probe.warnings.is_empty(), "{:?}", probe.warnings);
}

#[test]
fn parses_debian_x86_64_low_disk_output() {
    let probe = parse_probe_output("user@debian", DEBIAN_LOW_DISK).unwrap();
    assert_eq!(probe.host, "user@debian");
    assert_eq!(probe.os, "linux");
    assert_eq!(probe.target, "linux-x86_64");
    assert_eq!(probe.cpus, 8);
    assert_eq!(probe.gpu.as_deref(), Some("NVIDIA GeForce RTX 4090"));
    assert!(probe.missing_conductor.is_empty());
    assert!(probe.missing_worker.is_empty());
    assert_eq!(probe.warnings.len(), 2, "{:?}", probe.warnings);
    assert!(
        probe.warnings.iter().any(|w| w.contains("low disk")),
        "{:?}",
        probe.warnings
    );
    assert!(
        probe.warnings.iter().any(|w| w.contains("% full")),
        "{:?}",
        probe.warnings
    );
}

#[test]
fn parses_macos_output() {
    let probe = parse_probe_output("", MACOS_OUTPUT).unwrap();
    assert_eq!(probe.host, "MacBook-Pro.local");
    assert_eq!(probe.os, "darwin");
    assert_eq!(probe.target, "darwin-arm64");
    assert_eq!(probe.cpus, 10);
    assert_eq!(probe.ram_bytes, 34_359_738_368);
    assert_eq!(
        probe.tools.get("tailscale").and_then(Option::as_deref),
        Some("/Applications/Tailscale.app/Contents/MacOS/Tailscale")
    );
    assert!(probe.missing_conductor.is_empty());
    assert!(probe.missing_worker.is_empty());
    assert!(probe.warnings.is_empty(), "{:?}", probe.warnings);
}

#[test]
fn warns_when_neither_tts_nor_uv_is_present() {
    let missing_tts = LINUX_ARM64_VPS.replace(
        "tool_bm-tts=/home/ubuntu/.local/bin/bm-tts",
        "tool_bm-tts=",
    );
    let probe = parse_probe_output("", &missing_tts).unwrap();
    assert_eq!(probe.missing_worker, ["bm", "uv/python3"]);
    assert!(
        probe
            .warnings
            .iter()
            .any(|w| w.contains("neither bm-tts nor uv")),
        "{:?}",
        probe.warnings
    );
}

#[cfg(unix)]
#[test]
fn rejects_identity_file_with_open_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("id_ed25519");
    std::fs::write(&key, "key").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    let path = key.to_str().unwrap();
    let error = check_identity_permissions(path).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("overly open permissions (0644)"), "{text}");
    assert!(text.contains("chmod 600"), "{text}");

    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(check_identity_permissions(path).is_ok());
}
