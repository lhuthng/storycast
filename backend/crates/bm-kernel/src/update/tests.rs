use super::*;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

/// Serves `routes` over HTTP on 127.0.0.1 and returns the base URL.
fn server(routes: BTreeMap<String, Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let routes = Arc::new(routes);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let routes = Arc::clone(&routes);
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let mut seen = Vec::new();
                loop {
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 {
                        return;
                    }
                    seen.extend_from_slice(&buf[..n]);
                    if seen.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&seen);
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (status, body) = match routes.get(&path) {
                    Some(body) => ("200 OK", body.clone()),
                    None => ("404 Not Found", b"missing".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            });
        }
    });
    format!("http://{address}")
}

fn tarball(name: &str, body: &[u8]) -> Vec<u8> {
    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, name, body).unwrap();
        builder.finish().unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar_bytes).unwrap();
    gz.finish().unwrap()
}

#[test]
fn a_matching_manifest_swaps_the_binary() {
    let body = tarball("bm", b"new binary");
    let manifest = serde_json::json!({
        "tag": "v0.2.5",
        "interface": 1,
        "assets": {
            "linux-x86_64": {
                "url": "/download",
                "sha256": sha256_hex(&body),
            }
        }
    });
    let mut routes = BTreeMap::new();
    routes.insert(
        "/manifest.json".to_owned(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    routes.insert("/download".to_owned(), body);
    let base = server(routes);
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("bm");
    std::fs::write(&exe, b"old binary").unwrap();
    install_update(&base, "linux-x86_64", &exe).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111,
            0o111
        );
    }
}

#[test]
fn the_sums_file_is_a_fallback_and_a_bad_checksum_changes_nothing() {
    let asset = "bm-linux-x86_64.tar.gz";
    let body = tarball("bm", b"new binary");
    let mut routes = BTreeMap::new();
    routes.insert(
        "/SHA256SUMS".to_owned(),
        format!("{}  {asset}\n{}  other.tar.gz\n", sha256_hex(&body), "00".repeat(32))
            .into_bytes(),
    );
    let base = server(routes);
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("bm");
    std::fs::write(&exe, b"old binary").unwrap();
    let missing = install_update(&base, "linux-x86_64", &exe).unwrap_err();
    assert!(format!("{missing:#}").contains("downloading"), "{missing:#}");
    assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");

    let mut routes = BTreeMap::new();
    let manifest = serde_json::json!({
        "assets": {
            "linux-x86_64": {
                "url": "/download",
                "sha256": "11".repeat(32),
            }
        }
    });
    routes.insert(
        "/manifest.json".to_owned(),
        serde_json::to_vec(&manifest).unwrap(),
    );
    routes.insert("/download".to_owned(), body);
    let base = server(routes);
    let error = install_update(&base, "linux-x86_64", &exe).unwrap_err();
    assert!(format!("{error:#}").contains("checksum mismatch"), "{error:#}");
    assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
}

#[test]
fn sums_lines_and_asset_names_are_parsed() {
    assert_eq!(
        parse_sums("abc  bm-linux-x86_64.tar.gz\n", "bm-linux-x86_64.tar.gz").as_deref(),
        Some("abc")
    );
    assert_eq!(parse_sums("abc *other", "bm"), None);
    assert_eq!(asset_name("windows-x86_64"), "bm-windows-x86_64.zip");
    assert_eq!(asset_name("darwin-arm64"), "bm-darwin-arm64.tar.gz");
}
