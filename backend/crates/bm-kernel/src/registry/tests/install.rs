use super::*;

fn routes_server(routes: Arc<Mutex<HashMap<String, Vec<u8>>>>) -> TestServer {
    TestServer::start(move |_, request| {
        let map = routes.lock().unwrap();
        match map.get(&request.path) {
            Some(body) => Response::ok(body.clone()),
            None => Response::status(404),
        }
    })
}

fn route(routes: &Arc<Mutex<HashMap<String, Vec<u8>>>>, path: &str, body: &[u8]) {
    routes.lock().unwrap().insert(path.to_owned(), body.to_vec());
}

fn blob_route(routes: &Arc<Mutex<HashMap<String, Vec<u8>>>>, bytes: &[u8]) -> String {
    let hash = sha256(bytes).to_string();
    route(routes, &format!("/blobs/{hash}"), bytes);
    hash
}

fn file_entry(path: &str, bytes: &[u8]) -> PackFile {
    PackFile {
        path: path.to_owned(),
        size: bytes.len() as u64,
        sha256: sha256(bytes).to_string(),
    }
}

#[test]
fn engine_heavy_dirs_do_not_count_toward_total_bytes() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path();
    let engine = store.join("origins/engines/chatterbox");
    let model = r#"return { name = "chatterbox", runtime = { kind = "onnx", languages = { "en-US" } } }"#;
    let retag = "return { tag = 'mood' }";
    write(&engine.join("model.lua"), model);
    write(&engine.join("functions/retag.lua"), retag);
    write_bytes(&engine.join("models/weights.bin"), &vec![7u8; 20_000]);
    write_bytes(&engine.join("runtime/lib.so"), &vec![9u8; 20_000]);
    write(&engine.join(".DS_Store"), "junk");
    write(&engine.join("functions/.hidden.lua"), "return {}");

    let expected = model.len() as u64 + retag.len() as u64;
    let entries = scan_store(store).unwrap();
    let engine_entry = entries
        .iter()
        .find(|entry| entry.kind == PackKind::Engines)
        .unwrap();
    assert_eq!(engine_entry.total_bytes, expected);

    let out = tempfile::tempdir().unwrap();
    let report = stage_store(store, out.path(), &[]).unwrap();
    assert_eq!(report.total_bytes, expected);
    let index: RegistryIndex =
        serde_json::from_slice(&fs::read(out.path().join("index.json")).unwrap()).unwrap();
    assert_eq!(index.packs[0].total_bytes, expected);
}

#[test]
fn install_update_removes_stale_files() {
    let old = b"old clip".to_vec();
    let new = b"new clip".to_vec();
    let manifest1 = r#"return { name = "Narrator", version = "1.0.0" }"#;
    let manifest2 = r#"return { name = "Narrator", version = "2.0.0" }"#;

    let routes = Arc::new(Mutex::new(HashMap::new()));
    let mut first = PackManifest {
        id: "narrator".to_owned(),
        kind: PackKind::Voices,
        version: "1.0.0".to_owned(),
        files: vec![
            file_entry("manifest.lua", manifest1.as_bytes()),
            file_entry("clips/old.bin", &old),
        ],
    };
    first.files[0].sha256 = blob_route(&routes, manifest1.as_bytes());
    first.files[1].sha256 = blob_route(&routes, &old);
    let mut second = PackManifest {
        id: "narrator".to_owned(),
        kind: PackKind::Voices,
        version: "2.0.0".to_owned(),
        files: vec![
            file_entry("manifest.lua", manifest2.as_bytes()),
            file_entry("clips/new.bin", &new),
        ],
    };
    second.files[0].sha256 = blob_route(&routes, manifest2.as_bytes());
    second.files[1].sha256 = blob_route(&routes, &new);
    route(
        &routes,
        "/voices/narrator/manifest.json",
        &serde_json::to_vec(&first).unwrap(),
    );

    let server = routes_server(Arc::clone(&routes));
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::new(root.path(), &server.base);
    registry.install_pack(PackKind::Voices, "narrator").unwrap();
    let dest = root.path().join("origins/voices/narrator");
    assert_eq!(fs::read(dest.join("clips/old.bin")).unwrap(), old);

    route(
        &routes,
        "/voices/narrator/manifest.json",
        &serde_json::to_vec(&second).unwrap(),
    );
    let update = registry.install_pack(PackKind::Voices, "narrator").unwrap();
    assert_eq!(update.version, "2.0.0");
    assert_eq!(
        fs::read(dest.join("manifest.lua")).unwrap(),
        manifest2.as_bytes()
    );
    assert!(!dest.join("clips/old.bin").exists());
    assert_eq!(fs::read(dest.join("clips/new.bin")).unwrap(), new);
}

#[test]
fn engine_update_preserves_models_directory() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path();
    let engine = store.join("origins/engines/chatterbox");
    write(&engine.join("model.lua"), "return { name = 'chatterbox', version = '1.0.0' }");
    write(&engine.join("functions/old.lua"), "return { old = true }");
    write_bytes(&engine.join("models/weights.bin"), b"weights");

    let model = r#"return { name = "chatterbox", version = "2.0.0" }"#;
    let retag = "return { name = 'retag' }";
    let routes = Arc::new(Mutex::new(HashMap::new()));
    let mut manifest = PackManifest {
        id: "chatterbox".to_owned(),
        kind: PackKind::Engines,
        version: "2.0.0".to_owned(),
        files: vec![
            file_entry("model.lua", model.as_bytes()),
            file_entry("functions/retag.lua", retag.as_bytes()),
        ],
    };
    manifest.files[0].sha256 = blob_route(&routes, model.as_bytes());
    manifest.files[1].sha256 = blob_route(&routes, retag.as_bytes());
    route(
        &routes,
        "/engines/chatterbox/manifest.json",
        &serde_json::to_vec(&manifest).unwrap(),
    );

    let server = routes_server(routes);
    let registry = Registry::new(store, &server.base);
    registry.install_pack(PackKind::Engines, "chatterbox").unwrap();

    assert_eq!(fs::read(engine.join("models/weights.bin")).unwrap(), b"weights");
    assert_eq!(fs::read(engine.join("model.lua")).unwrap(), model.as_bytes());
    assert_eq!(
        fs::read(engine.join("functions/retag.lua")).unwrap(),
        retag.as_bytes()
    );
    assert!(!engine.join("functions/old.lua").exists());
}

#[test]
fn install_sha_failure_leaves_existing_dest_untouched() {
    let good = b"good bytes".to_vec();
    let bad_hash = sha256(b"expected bad").to_string();
    let routes = Arc::new(Mutex::new(HashMap::new()));
    let good_hash = blob_route(&routes, &good);
    route(&routes, &format!("/blobs/{bad_hash}"), b"wrong bytes");
    let manifest = PackManifest {
        id: "bad".to_owned(),
        kind: PackKind::Voices,
        version: "1.0.0".to_owned(),
        files: vec![
            PackFile {
                path: "manifest.lua".to_owned(),
                size: good.len() as u64,
                sha256: good_hash,
            },
            PackFile {
                path: "clips/bad.bin".to_owned(),
                size: 11,
                sha256: bad_hash,
            },
        ],
    };
    route(
        &routes,
        "/voices/bad/manifest.json",
        &serde_json::to_vec(&manifest).unwrap(),
    );

    let server = routes_server(routes);
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("origins/voices/bad");
    write_bytes(&dest.join("manifest.lua"), b"keep");
    let registry = Registry::new(root.path(), &server.base);
    let error = registry.install_pack(PackKind::Voices, "bad").unwrap_err();
    assert!(format!("{error:#}").contains("arrived as"), "{error:#}");

    assert_eq!(fs::read(dest.join("manifest.lua")).unwrap(), b"keep");
    assert!(!dest.join("clips/bad.bin").exists());
    assert!(!dest.join("clips").exists());
    let leftovers: Vec<String> = fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".install-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn install_rejects_invalid_id_and_version_segments() {
    let manifest = PackManifest {
        id: "narrator".to_owned(),
        kind: PackKind::Voices,
        version: "bad name".to_owned(),
        files: Vec::new(),
    };
    let routes = Arc::new(Mutex::new(HashMap::new()));
    route(
        &routes,
        "/voices/narrator/manifest.json",
        &serde_json::to_vec(&manifest).unwrap(),
    );
    let server = routes_server(routes);
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::new(root.path(), &server.base);

    let error = registry
        .install_pack(PackKind::Voices, "bad name")
        .unwrap_err();
    assert!(format!("{error:#}").contains("pack id"), "{error:#}");
    let error = registry.install_pack(PackKind::Voices, "narrator").unwrap_err();
    assert!(format!("{error:#}").contains("version"), "{error:#}");
    assert!(format!("{error:#}").contains("is not a name"), "{error:#}");
    assert!(!root.path().join("origins/voices/narrator").exists());
}

#[test]
fn stage_store_rehashes_blobs_and_prunes_stale_manifests() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path();
    write(
        &store.join("origins/voices/narrator/manifest.lua"),
        r#"return { name = "Narrator", version = "1.0.0" }"#,
    );
    let out = tempfile::tempdir().unwrap();
    let old_dir = out.path().join("voices/gone");
    write(&old_dir.join("manifest.json"), "{}");
    let report = stage_store(store, out.path(), &[PackKind::Voices]).unwrap();
    assert_eq!(report.packs, 1);
    assert!(!old_dir.exists());
    assert!(out.path().join("voices/narrator/manifest.json").is_file());

    let manifest: PackManifest =
        serde_json::from_slice(&fs::read(out.path().join("voices/narrator/manifest.json")).unwrap())
            .unwrap();
    let hash = manifest.files[0].sha256.clone();
    let blob = out.path().join("blobs").join(&hash);
    assert!(blob.is_file());
    fs::write(&blob, b"corrupted same-ish length? no").unwrap();
    let again = stage_store(store, out.path(), &[PackKind::Voices]).unwrap();
    assert_eq!(again.blobs_written, 1);
    assert_eq!(again.blobs_reused, 0);
    let repaired = fs::read(&blob).unwrap();
    assert_eq!(sha256(&repaired).to_string(), hash);
}
