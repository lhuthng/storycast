use super::*;

fn count_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| if path.is_dir() { count_files(&path) } else { 1 })
        .sum()
}

#[test]
fn opening_writes_nothing_and_a_blob_makes_its_directory() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path());
    assert_eq!(count_files(root.path()), 0);
    assert!(!root.path().join("audio").exists());
    store.put(BlobKind::Audio, b"abc").unwrap();
    assert!(root.path().join("audio").is_dir());
    assert!(!root.path().join("text").exists());
}

#[test]
fn a_blob_round_trips_under_its_hash() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path());
    let blob = store.put(BlobKind::Audio, b"abc").unwrap();
    assert_eq!(
        blob,
        BlobRef {
            kind: BlobKind::Audio,
            hash: sha256(b"abc"),
            size: 3,
        }
    );
    let hash = sha256(b"abc").to_string();
    let expected = root.path().join("audio").join("ba").join(&hash);
    assert_eq!(store.path(BlobKind::Audio, &blob.hash), expected);
    assert!(expected.is_file());
    assert!(store.has(BlobKind::Audio, &blob.hash));
    assert!(!store.has(BlobKind::Text, &blob.hash));
    assert_eq!(store.get(BlobKind::Audio, &blob.hash).unwrap(), b"abc");
    store.put(BlobKind::Model, b"weights").unwrap();
    store.put(BlobKind::Bundle, b"pack").unwrap();
}

#[test]
fn the_same_bytes_twice_leave_one_file() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path());
    let first = store.put(BlobKind::Text, b"same").unwrap();
    let second = store.put(BlobKind::Text, b"same").unwrap();
    assert_eq!(first, second);
    assert_eq!(count_files(root.path()), 1);
    store.put(BlobKind::Text, b"other").unwrap();
    assert_eq!(count_files(root.path()), 2);
}

#[test]
fn a_missing_blob_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path());
    let hash = sha256(b"nothing");
    assert!(!store.has(BlobKind::Text, &hash));
    let err = store.get(BlobKind::Text, &hash).unwrap_err().to_string();
    assert!(err.contains("reading the blob"), "{err}");
    assert!(err.contains(&hash.to_string()), "{err}");
}

#[test]
fn replace_writes_over_what_is_there() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path());
    let blob = store.put(BlobKind::Text, b"same").unwrap();
    fs::write(store.path(BlobKind::Text, &blob.hash), b"zzz").unwrap();
    assert_eq!(store.replace(BlobKind::Text, b"same").unwrap(), blob);
    assert_eq!(
        fs::read(store.path(BlobKind::Text, &blob.hash)).unwrap(),
        b"same"
    );
    assert_eq!(count_files(root.path()), 1);
}

#[test]
fn the_json_helpers_use_the_text_kind() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path());
    let value = serde_json::json!({ "a": [1, 2] });
    let hash = store.put_json(&value).unwrap();
    assert_eq!(hash, sha256(br#"{"a":[1,2]}"#));
    assert_eq!(store.get_json::<serde_json::Value>(&hash).unwrap(), value);
    assert!(store.has(BlobKind::Text, &hash));
}
