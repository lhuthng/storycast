use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone)]
struct SeenRequest {
    path: String,
    if_none_match: Option<String>,
}

struct Response {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Response {
    fn ok(body: Vec<u8>) -> Response {
        Response {
            status: 200,
            headers: Vec::new(),
            body,
        }
    }

    fn status(status: u16) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn header(mut self, name: &'static str, value: &str) -> Response {
        self.headers.push((name, value.to_owned()));
        self
    }
}

struct TestServer {
    base: String,
    seen: Arc<Mutex<Vec<SeenRequest>>>,
}

impl TestServer {
    fn start(
        handler: impl Fn(usize, &SeenRequest) -> Response + Send + Sync + 'static,
    ) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            head.extend_from_slice(&buf[..n]);
                            if head.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                if head.is_empty() {
                    continue;
                }
                let text = String::from_utf8_lossy(&head);
                let mut lines = text.lines();
                let request_line = lines.next().unwrap_or("");
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_owned();
                let mut if_none_match = None;
                for line in lines {
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("if-none-match") {
                            if_none_match = Some(value.trim().to_owned());
                        }
                    }
                }
                let request = SeenRequest {
                    path,
                    if_none_match,
                };
                let hit = {
                    let mut seen = log.lock().unwrap();
                    seen.push(request.clone());
                    seen.len()
                };
                let response = handler(hit, &request);
                let reason = match response.status {
                    200 => "OK",
                    304 => "Not Modified",
                    404 => "Not Found",
                    500 => "Internal Server Error",
                    _ => "Answer",
                };
                let mut out = format!("HTTP/1.1 {} {reason}\r\n", response.status);
                for (name, value) in &response.headers {
                    out.push_str(&format!("{name}: {value}\r\n"));
                }
                out.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    response.body.len()
                ));
                let _ = stream.write_all(out.as_bytes());
                let _ = stream.write_all(&response.body);
            }
        });
        TestServer {
            base: format!("http://{address}"),
            seen,
        }
    }

    fn hits(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn requests(&self) -> Vec<SeenRequest> {
        self.seen.lock().unwrap().clone()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn index_bytes(index: &RegistryIndex) -> Vec<u8> {
    serde_json::to_vec(index).unwrap()
}

fn entry(kind: PackKind, id: &str, version: &str, hash: &str) -> CatalogEntry {
    CatalogEntry {
        id: id.to_owned(),
        kind,
        name: id.to_owned(),
        version: version.to_owned(),
        language: None,
        tags: Vec::new(),
        item_count: 0,
        total_bytes: 0,
        manifest_hash: hash.to_owned(),
        updated_at: String::new(),
    }
}

const REPAIR: &str = r#"
return {
  point = "digest.repair",
  summary = "Proofread one part.",
  tags = { "language", "vi" },
  prompt = { { name = "rules", order = 10, text = "Fix only clear errors." } },
  post = function(ctx, raw) return raw end,
  gate = function(ctx, output) return { action = "next" } end,
}
"#;

#[test]
fn scan_collects_origins_and_scripts_with_metadata() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path();

    write(
        &store.join("origins/voices/narrator/manifest.lua"),
        r#"return {
  name = "Narrator",
  language = "en-US",
  voices = {
    { id = "narrator/f1", tags = { "female", "narrator" }, clips = {} },
    { id = "narrator/m1", tags = { "male", "narrator" }, clips = {} },
  },
}"#,
    );
    write(&store.join("origins/voices/narrator/clips/clip-1"), "abc");

    write(
        &store.join("origins/packs/sfx/manifest.lua"),
        r#"return { name = "SFX", version = "2.0.0", assets = "assets/" }"#,
    );
    write(
        &store.join("origins/packs/sfx/assets/sounds.lua"),
        r#"return {
  { id = "rain", mode = "bed", tags = { "rain", "calm" }, files = {} },
  { id = "hit", mode = "hit", tags = { "hit", "calm" }, files = {} },
}"#,
    );
    write(&store.join("origins/packs/sfx/assets/files/blob"), "snd");

    write(
        &store.join("origins/adapters/system-en-US/manifest.lua"),
        r#"return {
  name = "system-en-US",
  version = "2026-12-15",
  functions = { "functions/bible.lua", "functions/staging.lua" },
}"#,
    );

    write(
        &store.join("origins/engines/chatterbox/model.lua"),
        r#"return {
  name = "chatterbox",
  runtime = { kind = "onnx", languages = { "en-US" } },
}"#,
    );
    write(
        &store.join("origins/engines/chatterbox/functions/retag.lua"),
        "return {}",
    );

    write(
        &store.join("library/scripts/demo/1.0.0/functions/repair.lua"),
        REPAIR,
    );

    let entries = scan_store(store).unwrap();
    let kinds: Vec<PackKind> = entries.iter().map(|entry| entry.kind).collect();
    assert_eq!(
        kinds,
        [
            PackKind::Voices,
            PackKind::Packs,
            PackKind::Scripts,
            PackKind::Adapters,
            PackKind::Engines,
        ]
    );

    let find = |kind: PackKind, id: &str| {
        entries
            .iter()
            .find(|entry| entry.kind == kind && entry.id == id)
            .unwrap()
    };

    let voices = find(PackKind::Voices, "narrator");
    assert_eq!(voices.name, "Narrator");
    assert_eq!(voices.version, "1.0.0");
    assert_eq!(voices.language.as_deref(), Some("en-US"));
    assert_eq!(voices.tags, ["female", "male", "narrator"]);
    assert_eq!(voices.item_count, 2);
    assert!(voices.total_bytes >= 3);
    assert_eq!(voices.manifest_hash.len(), 64);

    let pack = find(PackKind::Packs, "sfx");
    assert_eq!(pack.version, "2.0.0");
    assert_eq!(pack.tags, ["calm", "hit", "rain"]);
    assert_eq!(pack.item_count, 2);
    assert!(pack.total_bytes >= 3);

    let scripts = find(PackKind::Scripts, "demo");
    assert_eq!(scripts.version, "1.0.0");
    assert_eq!(scripts.tags, ["language", "vi"]);
    assert_eq!(scripts.item_count, 1);
    assert_eq!(scripts.manifest_hash.len(), 64);

    let adapters = find(PackKind::Adapters, "system-en-US");
    assert_eq!(adapters.version, "2026-12-15");
    assert_eq!(adapters.item_count, 2);
    assert_eq!(adapters.language, None);

    let engines = find(PackKind::Engines, "chatterbox");
    assert_eq!(engines.language.as_deref(), Some("en-US"));
    assert_eq!(engines.item_count, 1);
    for entry in &entries {
        assert!(
            entry.updated_at.ends_with('Z') && entry.updated_at.contains('T'),
            "{}",
            entry.updated_at
        );
    }

    let built = build_index(store).unwrap();
    assert_eq!(built.packs, entries);
    let registry = Registry::new(store, "http://registry.test");
    assert_eq!(registry.scan_local().unwrap(), entries);
    assert_eq!(registry.local_index().unwrap(), built);

    let empty = tempfile::tempdir().unwrap();
    assert!(scan_store(empty.path()).unwrap().is_empty());
    assert!(build_index(empty.path()).unwrap().packs.is_empty());
}

#[test]
fn merge_reports_installed_update_remote_local_and_modified() {
    let h1 = "11".repeat(32);
    let h2 = "22".repeat(32);
    let h3 = "33".repeat(32);
    let h4 = "44".repeat(32);

    let index = RegistryIndex {
        packs: vec![
            entry(PackKind::Voices, "installed", "1.0.0", &h1),
            entry(PackKind::Packs, "update", "2.0.0", &h2),
            entry(PackKind::Scripts, "modified", "1.0.0", &h2),
            entry(PackKind::Adapters, "remote", "1.0.0", &h3),
        ],
    };
    let local = vec![
        entry(PackKind::Voices, "installed", "1.0.0", &h1),
        entry(PackKind::Packs, "update", "1.0.0", &h1),
        entry(PackKind::Scripts, "modified", "2.0.0", &h1),
        entry(PackKind::Engines, "local", "1.0.0", &h4),
    ];
    let merged = merge_index(&index, &local);
    let status = |id: &str| {
        merged
            .iter()
            .find(|pack| pack.entry.id == id)
            .unwrap()
            .status
    };
    assert_eq!(status("installed"), PackStatus::Installed);
    assert_eq!(status("update"), PackStatus::UpdateAvailable);
    assert_eq!(status("modified"), PackStatus::LocalModified);
    assert_eq!(status("remote"), PackStatus::RemoteOnly);
    assert_eq!(status("local"), PackStatus::LocalOnly);
    assert_eq!(merged.len(), 5);

    let order: Vec<&str> = merged.iter().map(|pack| pack.entry.id.as_str()).collect();
    assert_eq!(
        order,
        ["installed", "update", "modified", "remote", "local"]
    );
    let local_only = merged.iter().find(|pack| pack.entry.id == "local").unwrap();
    assert_eq!(local_only.entry.kind, PackKind::Engines);
    let remote_only = merged.iter().find(|pack| pack.entry.id == "remote").unwrap();
    assert_eq!(remote_only.entry.kind, PackKind::Adapters);

    let same_hash = merge_index(
        &RegistryIndex {
            packs: vec![entry(PackKind::Voices, "a", "1.0.0", &h1)],
        },
        &[entry(PackKind::Voices, "a", "1.0.0", &h1)],
    );
    assert_eq!(same_hash[0].status, PackStatus::Installed);

    let old_versions = merge_index(
        &RegistryIndex {
            packs: vec![entry(PackKind::Voices, "a", "2.0.0", &h1)],
        },
        &[entry(PackKind::Voices, "a", "1.0.0", &h2)],
    );
    assert_eq!(old_versions[0].status, PackStatus::UpdateAvailable);
    assert_eq!(version_cmp("1.10.0", "1.9.0"), Ordering::Greater);
    assert_eq!(version_cmp("1.0.0", "1.0.0"), Ordering::Equal);
}

#[test]
fn etag_fetch_caches_index_and_falls_back_when_offline() {
    let index = RegistryIndex {
        packs: vec![entry(PackKind::Voices, "narrator", "1.0.0", &"ab".repeat(32))],
    };
    let body = index_bytes(&index);
    let server = TestServer::start({
        let body = body.clone();
        move |_, request| {
            if request.path != "/index.json" {
                return Response::status(404);
            }
            if request.if_none_match.as_deref() == Some("\"v1\"") {
                Response::status(304).header("etag", "\"v1\"")
            } else {
                Response::ok(body.clone())
                    .header("etag", "\"v1\"")
                    .header("content-type", "application/json")
            }
        }
    });
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::new(root.path(), &server.base);

    let first = registry.fetch_index_with_meta().unwrap();
    assert!(!first.offline);
    assert_eq!(first.etag.as_deref(), Some("\"v1\""));
    assert_eq!(first.index, index);
    assert_eq!(server.hits(), 1);
    let cached_path = registry.cached_index_path();
    assert_eq!(
        cached_path,
        root.path().join("cache/registry/index.json")
    );
    assert_eq!(
        serde_json::from_slice::<RegistryIndex>(&fs::read(&cached_path).unwrap()).unwrap(),
        index
    );
    assert_eq!(registry.fetch_index().unwrap(), index);

    let second = registry.fetch_index_with_meta().unwrap();
    assert!(!second.offline);
    assert_eq!(second.index, index);
    assert_eq!(server.hits(), 3);
    let requests = server.requests();
    assert_eq!(requests[1].path, "/index.json");
    assert_eq!(requests[1].if_none_match.as_deref(), Some("\"v1\""));
    assert_eq!(requests[2].if_none_match.as_deref(), Some("\"v1\""));

    let failing = TestServer::start(|_, _| Response::status(500));
    let offline = Registry::new(root.path(), &failing.base)
        .fetch_index_with_meta()
        .unwrap();
    assert!(offline.offline);
    assert_eq!(offline.index, index);
    assert_eq!(offline.etag.as_deref(), Some("\"v1\""));

    let fresh = tempfile::tempdir().unwrap();
    let error = Registry::new(fresh.path(), &failing.base)
        .fetch_index()
        .unwrap_err();
    assert!(format!("{error:#}").contains("no cached index"), "{error:#}");
}

#[test]
fn preview_downloads_once_caches_by_hash_and_rejects_bad_bytes() {
    let clip = b"preview clip bytes".to_vec();
    let hash = sha256(&clip);
    let server = TestServer::start({
        let clip = clip.clone();
        let hash = hash.to_string();
        move |_, request| {
            if request.path == format!("/blobs/{hash}") {
                Response::ok(clip.clone()).header("content-type", "audio/wav")
            } else {
                Response::status(404)
            }
        }
    });
    let root = tempfile::tempdir().unwrap();
    let registry = Registry::new(root.path(), &server.base);

    assert_eq!(registry.fetch_preview(&hash).unwrap(), clip);
    assert_eq!(server.hits(), 1);
    assert_eq!(registry.preview_path(&hash), root.path().join("cache/previews").join(hash.to_string()));
    assert_eq!(fs::read(registry.preview_path(&hash)).unwrap(), clip);

    assert_eq!(registry.fetch_preview(&hash).unwrap(), clip);
    assert_eq!(server.hits(), 1);

    fs::write(registry.preview_path(&hash), b"corrupt").unwrap();
    assert_eq!(registry.fetch_preview(&hash).unwrap(), clip);
    assert_eq!(server.hits(), 2);

    let offline = Registry::new(root.path(), "http://127.0.0.1:1");
    assert_eq!(offline.fetch_preview(&hash).unwrap(), clip);

    let expected = sha256(b"expected");
    let wrong = TestServer::start(|_, _| Response::ok(b"other".to_vec()));
    let fresh = tempfile::tempdir().unwrap();
    let bad = Registry::new(fresh.path(), &wrong.base);
    let error = bad.fetch_preview(&expected).unwrap_err();
    assert!(format!("{error:#}").contains("arrived as"), "{error:#}");
    assert!(!bad.preview_path(&expected).exists());
}
