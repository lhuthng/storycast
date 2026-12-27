use super::*;

#[test]
fn a_token_encodes_and_decodes_round_trip() {
    let token = JoinToken::new(
        "192.168.1.5:9000",
        "ab".repeat(16).as_str(),
        &"cd".repeat(32),
        "dev-407c274",
        "lhuthng/storycast",
    );
    let encoded = token.encode();
    assert!(!encoded.contains('+'), "{encoded}");
    assert!(!encoded.contains('/'), "{encoded}");
    assert!(!encoded.contains('='), "{encoded}");
    assert_eq!(JoinToken::decode(&encoded).unwrap(), token);
}

#[test]
fn a_token_without_its_parts_is_refused() {
    let bad = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::json!({"at": "x:1", "secret": "", "pin": "p"}).to_string());
    assert!(JoinToken::decode(&bad).is_err());
    assert!(JoinToken::decode("not a token").is_err());
}

#[test]
fn writing_a_token_makes_the_worker_files() {
    let dir = tempfile::tempdir().unwrap();
    let token = JoinToken::new(
        "127.0.0.1:9000",
        "s3",
        &"ab".repeat(32),
        "v0.2.5",
        "lhuthng/storycast",
    );
    token.write(dir.path()).unwrap();
    let info: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("conductor.json")).unwrap())
            .unwrap();
    assert_eq!(info["address"], serde_json::json!("127.0.0.1:9000"));
    assert_eq!(info["tls_pin"], serde_json::json!("ab".repeat(32)));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("join-secret"))
            .unwrap()
            .trim(),
        "s3"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("join-secret"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
