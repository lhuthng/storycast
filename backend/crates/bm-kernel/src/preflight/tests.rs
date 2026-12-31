use super::*;

use bm_protocol::CatalogEntry;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

fn spawn_index_server(packs: Vec<CatalogEntry>) -> String {
    let body = serde_json::to_vec(&RegistryIndex { packs }).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let header = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    format!("http://{addr}")
}

fn entry(kind: PackKind, id: &str, version: &str) -> CatalogEntry {
    CatalogEntry {
        id: id.to_owned(),
        kind,
        name: id.to_owned(),
        version: version.to_owned(),
        language: None,
        tags: Vec::new(),
        summary: None,
        covers: Vec::new(),
        args: Vec::new(),
        limits: None,
        item_count: 0,
        total_bytes: 0,
        manifest_hash: String::new(),
        updated_at: String::new(),
    }
}

fn workspace_with(root: &Path, config: Value) -> Workspace {
    Workspace::create_with(root, "book", &config).unwrap()
}

fn install_local(store: &Path, kind: PackKind, id: &str) {
    let manifest = match kind {
        PackKind::Engines => "model.lua",
        _ => "manifest.lua",
    };
    let dir = store.join("origins").join(kind.as_str()).join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(manifest),
        format!("return {{ name = \"{id}\", version = \"1.0.0\" }}"),
    )
    .unwrap();
}

#[test]
fn missing_pack_found_on_cdn_offers_install_fix() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with(dir.path(), serde_json::json!({ "sound": { "packs": ["sfx"] } }));
    let store = tempfile::tempdir().unwrap();
    let url = spawn_index_server(vec![entry(PackKind::Packs, "sfx", "1.0.0")]);

    let report = check_workspace(&ws, store.path(), &url, &[]);
    assert!(!report.ok);
    assert!(report.registry_reachable);
    let issue = report
        .issues
        .iter()
        .find(|i| i.code == "missing_pack")
        .expect("missing_pack issue");
    assert_eq!(issue.severity, PreflightSeverity::Blocker);
    assert!(issue.fixes.contains(&PreflightFix::InstallPack {
        kind: PackKind::Packs,
        id: "sfx".to_owned(),
        label: "Install from CDN".to_owned(),
    }));
    assert!(issue.fixes.iter().any(|fix| matches!(
        fix,
        PreflightFix::RemoveSetting { setting, value, .. }
            if setting == "sound.packs" && value == "sfx"
    )));
}

#[test]
fn unknown_pack_offers_remove_setting_fix() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with(dir.path(), serde_json::json!({ "sound": { "packs": ["ghost"] } }));
    let store = tempfile::tempdir().unwrap();
    let url = spawn_index_server(Vec::new());

    let report = check_workspace(&ws, store.path(), &url, &[]);
    assert!(!report.ok);
    let issue = report
        .issues
        .iter()
        .find(|i| i.code == "unknown_pack")
        .expect("unknown_pack issue");
    assert_eq!(issue.severity, PreflightSeverity::Blocker);
    assert!(!issue
        .fixes
        .iter()
        .any(|fix| matches!(fix, PreflightFix::InstallPack { .. })));
    assert_eq!(
        issue.fixes,
        vec![PreflightFix::RemoveSetting {
            setting: "sound.packs".to_owned(),
            value: "ghost".to_owned(),
            label: "Remove".to_owned(),
        }]
    );
}

#[test]
fn all_resources_present_reports_ok() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with(
        dir.path(),
        serde_json::json!({
            "sound": { "packs": ["sfx"] },
            "casting": { "voice_packs": ["vi"] },
            "language": { "adapter": "system-en-US" },
            "models": { "engine": "chatterbox" },
            "crawl": { "crawler": "storya" },
        }),
    );
    let store = tempfile::tempdir().unwrap();
    install_local(store.path(), PackKind::Packs, "sfx");
    install_local(store.path(), PackKind::Voices, "vi");
    install_local(store.path(), PackKind::Adapters, "system-en-US");
    install_local(store.path(), PackKind::Engines, "chatterbox");
    let url = spawn_index_server(vec![
        entry(PackKind::Packs, "sfx", "1.0.0"),
        entry(PackKind::Voices, "vi", "1.0.0"),
        entry(PackKind::Adapters, "system-en-US", "1.0.0"),
        entry(PackKind::Engines, "chatterbox", "1.0.0"),
    ]);

    let report = check_workspace(
        &ws,
        store.path(),
        &url,
        &["tts:chatterbox".to_owned()],
    );
    assert!(report.ok, "{:?}", report.issues);
    assert!(report.registry_reachable);
    assert!(report
        .issues
        .iter()
        .all(|issue| issue.severity != PreflightSeverity::Blocker));
}

#[test]
fn unreachable_registry_degrades_gracefully() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with(dir.path(), serde_json::json!({ "sound": { "packs": ["sfx"] } }));
    let store = tempfile::tempdir().unwrap();

    let report = check_workspace(&ws, store.path(), "http://127.0.0.1:1", &[]);
    assert!(!report.registry_reachable);
    assert!(!report.ok);
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.code == "registry_unreachable"));
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.code == "unknown_pack"));
}

#[test]
fn installed_pack_with_newer_remote_version_warns_update() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with(dir.path(), serde_json::json!({ "sound": { "packs": ["sfx"] } }));
    let store = tempfile::tempdir().unwrap();
    install_local(store.path(), PackKind::Packs, "sfx");
    let url = spawn_index_server(vec![entry(PackKind::Packs, "sfx", "2.0.0")]);

    let report = check_workspace(&ws, store.path(), &url, &[]);
    assert!(report.ok);
    let issue = report
        .issues
        .iter()
        .find(|i| i.code == "pack_update")
        .expect("pack_update issue");
    assert_eq!(issue.severity, PreflightSeverity::Warning);
    assert_eq!(
        issue.fixes,
        vec![PreflightFix::UpdatePack {
            kind: PackKind::Packs,
            id: "sfx".to_owned(),
            label: "Update".to_owned(),
        }]
    );
}

#[test]
fn engine_without_matching_worker_warns() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace_with(dir.path(), serde_json::json!({ "models": { "engine": "chatterbox" } }));
    let store = tempfile::tempdir().unwrap();
    install_local(store.path(), PackKind::Engines, "chatterbox");
    let url = spawn_index_server(vec![entry(PackKind::Engines, "chatterbox", "1.0.0")]);

    let report = check_workspace(&ws, store.path(), &url, &["ffmpeg".to_owned()]);
    assert!(report.ok);
    assert!(report
        .issues
        .iter()
        .any(|issue| issue.code == "no_engine_worker"));

    let matched = check_workspace(&ws, store.path(), &url, &["tts:chatterbox".to_owned()]);
    assert!(!matched
        .issues
        .iter()
        .any(|issue| issue.code == "no_engine_worker"));
}
