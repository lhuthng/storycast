use super::*;

#[test]
fn uname_lines_map_to_release_targets() {
    assert_eq!(parse_uname("Linux x86_64"), Some("linux-x86_64"));
    assert_eq!(parse_uname("Linux aarch64"), Some("linux-arm64"));
    assert_eq!(parse_uname("Darwin arm64"), Some("darwin-arm64"));
    assert_eq!(parse_uname("Darwin x86_64"), Some("darwin-x86_64"));
    assert_eq!(parse_uname("MINGW64_NT x86_64"), None);
    assert_eq!(parse_uname("Linux"), None);
}

#[test]
fn remote_dirs_expand_home_and_quote_the_rest() {
    assert_eq!(remote_dir("~/bm-worker"), "\"$HOME\"/'bm-worker'");
    assert_eq!(remote_dir("/opt/bm worker"), "'/opt/bm worker'");
}

#[test]
fn the_release_script_verifies_before_it_extracts() {
    let script = release_script(
        "https://github.com/lhuthng/storycast/releases/download/dev-407c274",
        "linux-x86_64",
        "~/bm-worker",
    );
    let verify = script.find("sha256sum -c").unwrap();
    let extract = script.find("tar -xzf").unwrap();
    assert!(verify < extract, "{script}");
    assert!(script.contains("bm-linux-x86_64.tar.gz"), "{script}");
    assert!(script.contains("install -m 755 bm \"$HOME\"/'bm-worker'/bm"), "{script}");
}

#[test]
fn the_systemd_unit_names_the_worker_command() {
    let raw = [
        "--root".to_owned(),
        "\"$HOME\"/'bm-worker'".to_owned(),
        "worker".to_owned(),
        "--at".to_owned(),
        "127.0.0.1:9000".to_owned(),
        "--name".to_owned(),
        "box".to_owned(),
    ];
    let script = service_script(
        "\"$HOME\"/'bm-worker'",
        "--root \"$HOME\"/'bm-worker' worker --at '127.0.0.1:9000' --name 'box'",
        &raw,
        "linux-x86_64",
    );
    assert!(script.contains("ExecStart=\"$HOME\"/'bm-worker'/bm --root"), "{script}");
    assert!(script.contains("systemctl --user enable --now bm-worker.service"), "{script}");
    assert!(!script.contains("nohup"), "{script}");
}

#[test]
fn the_launchd_plist_keeps_spaces_in_arguments() {
    let raw = [
        "--root".to_owned(),
        "/opt/bm worker".to_owned(),
        "worker".to_owned(),
        "--name".to_owned(),
        "my box".to_owned(),
    ];
    let script = service_script("/opt/bm worker", "", &raw, "darwin-arm64");
    assert!(script.contains("<string>/opt/bm worker</string>"), "{script}");
    assert!(script.contains("<string>my box</string>"), "{script}");
}
