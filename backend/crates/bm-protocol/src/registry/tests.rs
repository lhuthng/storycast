use super::*;
use serde_json::json;

#[test]
fn pack_kinds_serialize_lowercase_and_name_their_folders() {
    for (kind, text) in [
        (PackKind::Voices, "voices"),
        (PackKind::Packs, "packs"),
        (PackKind::Scripts, "scripts"),
        (PackKind::Adapters, "adapters"),
        (PackKind::Engines, "engines"),
    ] {
        assert_eq!(kind.as_str(), text);
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(text));
        assert_eq!(serde_json::from_value::<PackKind>(json!(text)).unwrap(), kind);
    }
}

#[test]
fn pack_statuses_serialize_snake_case() {
    for (status, text) in [
        (PackStatus::Installed, "installed"),
        (PackStatus::UpdateAvailable, "update_available"),
        (PackStatus::RemoteOnly, "remote_only"),
        (PackStatus::LocalOnly, "local_only"),
        (PackStatus::LocalModified, "local_modified"),
    ] {
        assert_eq!(serde_json::to_value(status).unwrap(), json!(text));
        assert_eq!(
            serde_json::from_value::<PackStatus>(json!(text)).unwrap(),
            status
        );
    }
}

#[test]
fn catalog_entry_round_trips_and_defaults_optional_fields() {
    let full = CatalogEntry {
        id: "narrator".to_owned(),
        kind: PackKind::Voices,
        name: "Narrator".to_owned(),
        version: "1.2.0".to_owned(),
        language: Some("en-US".to_owned()),
        tags: vec!["adult".to_owned(), "narrator".to_owned()],
        summary: Some("English narrator voices.".to_owned()),
        covers: vec!["adult narrator".to_owned()],
        args: Vec::new(),
        limits: None,
        item_count: 2,
        total_bytes: 4096,
        manifest_hash: "ab".repeat(32),
        updated_at: "2026-12-25T00:00:00Z".to_owned(),
    };
    let text = serde_json::to_string(&full).unwrap();
    assert_eq!(serde_json::from_str::<CatalogEntry>(&text).unwrap(), full);

    let minimal: CatalogEntry = serde_json::from_value(json!({
        "id": "sfx",
        "kind": "packs",
        "name": "SFX",
    }))
    .unwrap();
    assert_eq!(minimal.version, "");
    assert_eq!(minimal.language, None);
    assert!(minimal.tags.is_empty());
    assert_eq!(minimal.item_count, 0);
    assert_eq!(minimal.total_bytes, 0);
    assert_eq!(minimal.manifest_hash, "");
    assert_eq!(minimal.updated_at, "");
}

#[test]
fn index_and_merged_pack_round_trip() {
    let index = RegistryIndex {
        packs: vec![CatalogEntry {
            id: "core".to_owned(),
            kind: PackKind::Scripts,
            name: "core".to_owned(),
            version: "1.0.0".to_owned(),
            language: None,
            tags: vec!["scripts".to_owned()],
            summary: None,
            covers: Vec::new(),
            args: Vec::new(),
            limits: None,
            item_count: 1,
            total_bytes: 12,
            manifest_hash: "cd".repeat(32),
            updated_at: "2026-12-25T00:00:00Z".to_owned(),
        }],
    };
    let text = serde_json::to_string(&index).unwrap();
    assert_eq!(serde_json::from_str::<RegistryIndex>(&text).unwrap(), index);
    assert_eq!(
        serde_json::from_value::<RegistryIndex>(json!({})).unwrap(),
        RegistryIndex::default()
    );

    let merged = MergedPack {
        entry: index.packs[0].clone(),
        status: PackStatus::UpdateAvailable,
    };
    let value = serde_json::to_value(&merged).unwrap();
    assert_eq!(value["id"], "core");
    assert_eq!(value["status"], "update_available");
    assert_eq!(serde_json::from_value::<MergedPack>(value).unwrap(), merged);
}
