use super::*;

#[test]
fn triples_map_to_normalized_targets() {
    assert_eq!(normalize_target("x86_64-unknown-linux-gnu"), "linux-x86_64");
    assert_eq!(normalize_target("aarch64-unknown-linux-musl"), "linux-arm64");
    assert_eq!(normalize_target("aarch64-apple-darwin"), "darwin-arm64");
    assert_eq!(normalize_target("x86_64-apple-darwin"), "darwin-x86_64");
    assert_eq!(normalize_target("x86_64-pc-windows-msvc"), "windows-x86_64");
    assert_eq!(normalize_target("riscv64gc-unknown-linux-gnu"), "unknown");
}

#[test]
fn version_fields_are_filled_and_text_is_one_line() {
    let value = json();
    assert_eq!(value["version"], serde_json::json!(VERSION));
    assert_eq!(value["target"], serde_json::json!(TARGET));
    assert!(value["dirty"].is_boolean());
    assert!(value["is_dev"].is_boolean());
    assert_eq!(value["interface"], serde_json::json!(crate::INTERFACE));
    let line = text();
    assert!(line.starts_with(&format!("bm {VERSION} ({GIT_SHA}")));
    assert!(!line.contains('\n'));
}
