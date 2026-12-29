use super::*;

#[test]
fn key_hint_handles_multibyte_keys_by_chars() {
    let entry = json!({ "api_key": "sk-密钥一二三四" });
    assert_eq!(key_hint(&entry), Some("••••一二三四".to_owned()));
    let short = json!({ "api_key": "密钥" });
    assert_eq!(key_hint(&short), Some("••••".to_owned()));
}

#[test]
fn normalized_base_url_ignores_trailing_slash_and_case() {
    assert_eq!(
        normalized_base_url(" HTTPS://Example.COM/v1/ "),
        normalized_base_url("https://example.com/v1")
    );
    assert_ne!(
        normalized_base_url("https://example.com/v1"),
        normalized_base_url("https://evil.example/v1")
    );
}

#[test]
fn models_cache_expires_after_ttl_and_on_fingerprint_change() {
    let cached = CachedModels {
        fingerprint: "fp".to_owned(),
        fetched_at: 1_000,
        models: Vec::new(),
    };
    assert!(models::cache_fresh(&cached, "fp", 1_299));
    assert!(!models::cache_fresh(&cached, "fp", 1_300));
    assert!(!models::cache_fresh(&cached, "other", 1_001));
}
