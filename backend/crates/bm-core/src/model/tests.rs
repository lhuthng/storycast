use super::*;
use std::net::TcpListener;
use std::path::PathBuf;

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bm-model-{tag}-{}-{}",
        std::process::id(),
        new_grant_id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn layout_at(root: &Path, engine: &str) -> Layout {
    let mut l = Layout::new(root);
    l.engine = engine.to_string();
    l
}

fn write_manifest(dir: &Path, name: &str, bytes: u64, sha: &str) {
    let doc = json!({
        "files": { name: { "bytes": bytes, "sha256": sha } }
    });
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
}

fn sha(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn status_walks_missing_broken_ready_outdated() {
    let root = temp_root("status");
    let layout = layout_at(&root, "vieneu");
    let dir = layout.models_dir();
    assert_eq!(layout.model_status().state, ModelState::Missing);

    write_manifest(&dir, "a.bin", 3, &sha("abc"));
    let s = status_at(&dir, "vieneu");
    assert_eq!(s.state, ModelState::Broken);
    assert_eq!(s.missing.as_deref(), Some("a.bin"));

    std::fs::write(dir.join("a.bin"), b"abc").unwrap();
    let s = status_at(&dir, "vieneu");
    assert_eq!(s.state, ModelState::Broken);
    assert_eq!(s.missing.as_deref(), Some("voices.json"));

    std::fs::write(dir.join("voices.json"), "{}").unwrap();
    let s = status_at(&dir, "vieneu");
    assert_eq!(s.state, ModelState::Ready);
    assert!(s.hash.is_some());

    std::fs::write(dir.join("a.bin"), b"ab").unwrap();
    let s = status_at(&dir, "vieneu");
    assert_eq!(s.state, ModelState::Broken);
    assert!(s.detail.unwrap_or_default().contains("3 bytes expected"));

    // Same length, different bytes: the cheap check passes, full verify does not.
    std::fs::write(dir.join("a.bin"), b"abd").unwrap();
    assert_eq!(status_at(&dir, "vieneu").state, ModelState::Ready);
    let full = verify_model(&layout);
    assert_eq!(full.state, ModelState::Broken);
    assert_eq!(full.missing.as_deref(), Some("a.bin"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_missing_pocket_model_asks_for_login_on_the_host_and_a_grant_on_workers() {
    let missing = ModelStatus::new("pocket", ModelState::Missing).with_missing("models/");
    assert_eq!(
        host_view(missing.clone(), "", false).state,
        ModelState::NeedsLogin
    );
    assert_eq!(
        host_view(missing.clone(), "", true).state,
        ModelState::Missing
    );
    assert_eq!(
        host_view(missing.clone(), "2026-12-16", false).state,
        ModelState::Missing
    );
    assert_eq!(worker_view(missing).state, ModelState::NeedsGrant);
    for state in [ModelState::Broken, ModelState::Outdated] {
        let damaged = ModelStatus::new("pocket", state);
        assert_eq!(
            worker_view(damaged).state,
            ModelState::NeedsGrant,
            "gated {state:?} needs a host grant to repair"
        );
    }

    let unblocked = ModelStatus::new("vieneu", ModelState::Missing);
    assert_eq!(
        host_view(unblocked.clone(), "", false).state,
        ModelState::Missing
    );
    assert_eq!(worker_view(unblocked).state, ModelState::Missing);
}

#[test]
fn the_pocket_declaration_pins_its_hugging_face_files() {
    let src = voices::hf_source("pocket").expect("pocket has a HF source");
    assert_eq!(src.repo, "kyutai/pocket-tts");
    assert!(src.gated);
    let names: Vec<&str> = src.files.iter().map(|f| f.name).collect();
    assert_eq!(names, vec!["pocket.safetensors", "tokenizer.json"]);
    assert!(expected_manifest_hash("pocket").is_some());
    assert!(voices::hf_source("vieneu").is_none());
    let url = hf_url(src, &src.files[0]);
    assert!(url.starts_with("https://huggingface.co/kyutai/pocket-tts/resolve/main/"));
}

#[test]
fn fetch_file_verifies_bytes_and_hash() {
    let root = temp_root("fetch");
    let body = b"hello model";
    let sha_hex = sha("hello model");
    let expected_len = body.len() as u64;
    let serve = move |status: &'static str, body: &'static [u8]| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = std::io::Read::read(&mut s, &mut buf);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body);
            }
        });
        addr
    };
    let good = serve("200 OK", body);
    let dest = root.join("model.bin");
    let mut seen = 0u64;
    fetch_file(
        &format!("http://{good}/m"),
        None,
        &dest,
        &sha_hex,
        expected_len,
        &mut |done, _| seen = done,
    )
    .unwrap();
    assert_eq!(seen, expected_len);
    assert_eq!(std::fs::read(&dest).unwrap(), body);

    let bad_sha = serve("200 OK", body);
    let out = root.join("bad.bin");
    let err = fetch_file(
        &format!("http://{bad_sha}/m"),
        None,
        &out,
        "0000",
        expected_len,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(matches!(err, ModelError::Corrupt(_)), "{err}");
    assert!(!out.exists());

    let unauth = serve("401 Unauthorized", b"no");
    let err = fetch_file(
        &format!("http://{unauth}/m"),
        Some("secret"),
        &root.join("no.bin"),
        &sha_hex,
        0,
        &mut |_, _| {},
    )
    .unwrap_err();
    assert!(matches!(err, ModelError::Unauthorized(_)), "{err}");
    let _ = std::fs::remove_dir_all(&root);
}
