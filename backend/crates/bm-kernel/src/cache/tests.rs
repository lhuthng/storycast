use super::*;
use crate::keys::sha256;
use std::io::Cursor;

fn age(cache: &Cache, kind: BlobKind, hash: &Hash32, seconds_ago: u64) {
    let path = cache.store().path(kind, hash);
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds_ago))
        .unwrap();
}

fn files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| if path.is_dir() { files(&path) } else { 1 })
        .sum()
}

#[test]
fn a_blob_lands_in_the_store_layout_and_counts_toward_the_cap() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 100);
    let blob = cache.put(BlobKind::Text, b"abc").unwrap();
    let path = root
        .path()
        .join("text")
        .join("ba")
        .join(sha256(b"abc").to_string());
    assert!(path.is_file());
    assert_eq!(cache.store().path(BlobKind::Text, &blob.hash), path);
    assert_eq!(cache.used().unwrap(), 3);
    assert_eq!(cache.cap(), 100);
}

#[test]
fn holds_is_true_only_when_the_file_hashes_to_its_name() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 100);
    let blob = cache.put(BlobKind::Text, b"abc").unwrap();
    assert!(cache.holds(BlobKind::Text, &blob.hash).unwrap());
    assert!(!cache.holds(BlobKind::Audio, &blob.hash).unwrap());
    fs::write(cache.store().path(BlobKind::Text, &blob.hash), b"zzz").unwrap();
    assert!(!cache.holds(BlobKind::Text, &blob.hash).unwrap());
}

#[test]
fn take_keeps_a_blob_that_hashes_to_its_name() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 100);
    let hash = sha256(b"hello");
    let mut from = Cursor::new(&b"hello world"[..]);
    let blob = cache.take(BlobKind::Text, &hash, 5, &mut from).unwrap();
    assert_eq!(
        blob,
        BlobRef {
            kind: BlobKind::Text,
            hash,
            size: 5,
        }
    );
    assert_eq!(
        fs::read(cache.store().path(BlobKind::Text, &hash)).unwrap(),
        b"hello"
    );
    let mut rest = Vec::new();
    from.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b" world");
}

#[test]
fn take_refuses_a_blob_under_another_hash_and_leaves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 100);
    let hash = sha256(b"hello");
    let mut from = Cursor::new(&b"world"[..]);
    let err = cache.take(BlobKind::Text, &hash, 5, &mut from).unwrap_err();
    assert!(err.to_string().contains("a blob arrived as"), "{err}");
    assert_eq!(files(root.path()), 0);
}

#[test]
fn take_refuses_a_short_blob_and_leaves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 100);
    let hash = sha256(b"0123456789");
    let mut from = Cursor::new(&b"hel"[..]);
    let err = cache
        .take(BlobKind::Text, &hash, 10, &mut from)
        .unwrap_err();
    assert!(err.to_string().contains("ended after 3"), "{err}");
    assert_eq!(files(root.path()), 0);
}

#[test]
fn take_replaces_a_cached_file_whose_hash_differed() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 100);
    let blob = cache.put(BlobKind::Text, b"same").unwrap();
    fs::write(cache.store().path(BlobKind::Text, &blob.hash), b"zzz").unwrap();
    let mut from = Cursor::new(&b"same"[..]);
    let taken = cache
        .take(BlobKind::Text, &blob.hash, 4, &mut from)
        .unwrap();
    assert_eq!(taken, blob);
    assert!(cache.holds(BlobKind::Text, &blob.hash).unwrap());
    assert_eq!(files(root.path()), 1);
}

#[test]
fn evict_removes_the_least_recently_used_first_and_says_how_much() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 6);
    let aaa = cache.put(BlobKind::Text, b"aaa").unwrap();
    let bbb = cache.put(BlobKind::Text, b"bbb").unwrap();
    let ccc = cache.put(BlobKind::Text, b"ccc").unwrap();
    age(&cache, BlobKind::Text, &aaa.hash, 300);
    age(&cache, BlobKind::Text, &bbb.hash, 200);
    age(&cache, BlobKind::Text, &ccc.hash, 100);
    assert_eq!(cache.evict(&[]).unwrap(), 3);
    assert!(!cache.store().has(BlobKind::Text, &aaa.hash));
    assert!(cache.store().has(BlobKind::Text, &bbb.hash));
    assert!(cache.store().has(BlobKind::Text, &ccc.hash));
}

#[test]
fn evict_keeps_what_is_pinned() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 6);
    let aaa = cache.put(BlobKind::Text, b"aaa").unwrap();
    let bbb = cache.put(BlobKind::Text, b"bbb").unwrap();
    let ccc = cache.put(BlobKind::Text, b"ccc").unwrap();
    age(&cache, BlobKind::Text, &aaa.hash, 300);
    age(&cache, BlobKind::Text, &bbb.hash, 200);
    age(&cache, BlobKind::Text, &ccc.hash, 100);
    let keep = [(BlobKind::Text, aaa.hash)];
    assert_eq!(cache.evict(&keep).unwrap(), 3);
    assert!(!cache.store().has(BlobKind::Text, &bbb.hash));
    assert!(cache.store().has(BlobKind::Text, &aaa.hash));
    assert!(cache.store().has(BlobKind::Text, &ccc.hash));
}

#[test]
fn a_use_touches_a_blob_so_it_is_evicted_last() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 3);
    let aaa = cache.put(BlobKind::Text, b"aaa").unwrap();
    let bb = cache.put(BlobKind::Text, b"bb").unwrap();
    age(&cache, BlobKind::Text, &aaa.hash, 100);
    age(&cache, BlobKind::Text, &bb.hash, 50);
    assert!(cache.holds(BlobKind::Text, &aaa.hash).unwrap());
    assert_eq!(cache.evict(&[]).unwrap(), 2);
    assert!(!cache.store().has(BlobKind::Text, &bb.hash));
    assert!(cache.store().has(BlobKind::Text, &aaa.hash));
}

#[test]
fn evict_removes_nothing_under_the_cap_or_when_all_is_pinned() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 9);
    let aaa = cache.put(BlobKind::Text, b"aaa").unwrap();
    let bbb = cache.put(BlobKind::Text, b"bbb").unwrap();
    let ccc = cache.put(BlobKind::Text, b"ccc").unwrap();
    assert_eq!(cache.evict(&[]).unwrap(), 0);
    assert_eq!(files(root.path()), 3);
    let smaller = Cache::open(root.path(), 6);
    let keep = [
        (BlobKind::Text, aaa.hash),
        (BlobKind::Text, bbb.hash),
        (BlobKind::Text, ccc.hash),
    ];
    assert_eq!(smaller.evict(&keep).unwrap(), 0);
    assert_eq!(files(root.path()), 3);
}

#[test]
fn a_cap_of_zero_empties_an_unpinned_cache() {
    let root = tempfile::tempdir().unwrap();
    let cache = Cache::open(root.path(), 0);
    let blob = cache.put(BlobKind::Text, b"abc").unwrap();
    assert_eq!(cache.evict(&[]).unwrap(), blob.size);
    assert_eq!(files(root.path()), 0);
}
