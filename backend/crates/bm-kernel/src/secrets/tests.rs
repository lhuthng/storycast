use super::*;

#[test]
fn a_secret_round_trips_and_the_file_shows_nothing_readable() {
    let dir = tempfile::tempdir().unwrap();
    let mut secrets = Secrets::open(dir.path()).unwrap();
    secrets.set("openrouter", "sk-test-0123456789").unwrap();
    let reopened = Secrets::open(dir.path()).unwrap();
    assert_eq!(
        reopened.get("openrouter").as_deref(),
        Some("sk-test-0123456789")
    );
    assert!(reopened.has("openrouter"));
    assert!(!reopened.has("other"));
    let bytes = std::fs::read(dir.path().join("secrets.bin")).unwrap();
    assert!(!bytes.windows(10).any(|w| w == b"openrouter"));
    assert!(!bytes.windows(7).any(|w| w == b"sk-test"));
}

#[test]
fn a_secret_is_replaced_and_another_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut secrets = Secrets::open(dir.path()).unwrap();
    secrets.set("one", "first").unwrap();
    secrets.set("two", "second").unwrap();
    secrets.set("one", "new").unwrap();
    let reopened = Secrets::open(dir.path()).unwrap();
    assert_eq!(reopened.get("one").as_deref(), Some("new"));
    assert_eq!(reopened.get("two").as_deref(), Some("second"));
}

#[test]
fn a_file_without_the_header_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secrets.bin"), b"hello").unwrap();
    let err = Secrets::open(dir.path()).unwrap_err().to_string();
    assert!(err.ends_with("secrets.bin is not a secrets file"), "{err}");
}

#[test]
fn a_name_outside_the_alphabet_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut secrets = Secrets::open(dir.path()).unwrap();
    let err = secrets.set("bad name", "x").unwrap_err().to_string();
    assert_eq!(err, "bad name is not a secret name");
}
