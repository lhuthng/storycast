use super::*;

#[test]
fn sha256_matches_the_known_answer() {
    assert_eq!(
        sha256(b"abc").to_string(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(sha256(b"abc").prefix(), "ba");
}

#[test]
fn a_field_is_length_prefixed_so_joined_text_is_unambiguous() {
    let ab_c = KeyBuilder::new().text("ab").text("c").finish();
    let a_bc = KeyBuilder::new().text("a").text("bc").finish();
    assert_ne!(ab_c, a_bc);
    assert_eq!(ab_c, KeyBuilder::new().text("ab").text("c").finish());
}

#[test]
fn every_input_of_a_key_changes_it() {
    let h = |s: &str| sha256(s.as_bytes());
    let key = artifact_key("SourceText", 1, &[Key::from(h("in"))], h("impl"), None);
    assert_eq!(
        key,
        artifact_key("SourceText", 1, &[Key::from(h("in"))], h("impl"), None)
    );
    assert_ne!(
        key,
        artifact_key("SourceText", 2, &[Key::from(h("in"))], h("impl"), None)
    );
    assert_ne!(
        key,
        artifact_key("ChapterText", 1, &[Key::from(h("in"))], h("impl"), None)
    );
    assert_ne!(
        key,
        artifact_key("SourceText", 1, &[Key::from(h("other"))], h("impl"), None)
    );
    assert_ne!(
        key,
        artifact_key("SourceText", 1, &[Key::from(h("in"))], h("other"), None)
    );
    assert_ne!(
        key,
        artifact_key("SourceText", 1, &[Key::from(h("in"))], h("impl"), Some(1))
    );
}

#[test]
fn impl_hash_follows_the_step_and_its_parts() {
    let a = impl_hash(StepId::DigestBible, 1, &[sha256(b"a")]);
    assert_eq!(a, impl_hash(StepId::DigestBible, 1, &[sha256(b"a")]));
    assert_ne!(a, impl_hash(StepId::DigestBible, 2, &[sha256(b"a")]));
    assert_ne!(a, impl_hash(StepId::DigestBible, 1, &[sha256(b"b")]));
    assert_ne!(a, impl_hash(StepId::DigestRepair, 1, &[sha256(b"a")]));
}

#[test]
fn keys_and_hashes_print_and_parse() {
    let key = KeyBuilder::new().text("x").finish();
    assert_eq!(key.to_string().parse::<Key>().unwrap(), key);
    assert_eq!(Key::from(Hash32::from(key)), key);
    assert!("zz".parse::<Key>().is_err());
    assert_eq!(
        serde_json::to_value(key).unwrap(),
        serde_json::json!(key.to_string())
    );
}
