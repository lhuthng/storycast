use super::*;

fn root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("core")).unwrap();
    std::fs::write(root.path().join("core").join("manifest.lua"), "return {}").unwrap();
    root
}

fn make(root: &Path, folder: &str, name: &str, manifest: &str) {
    let dir = root.join(folder).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(manifest), "return {}").unwrap();
}

#[test]
fn with_nothing_named_a_workspace_uses_core_and_itself() {
    let root = root();
    let ws = tempfile::tempdir().unwrap();
    let origins = select(root.path(), ws.path(), "mybook", &Settings::defaults()).unwrap();
    assert_eq!(origins.len(), 2);
    assert_eq!(origins[0].kind, OriginKind::Core);
    assert_eq!(origins[0].name, "core");
    assert_eq!(origins[0].dir, root.path().join("core"));
    assert_eq!(
        origins[0].manifest,
        root.path().join("core").join("manifest.lua")
    );
    assert_eq!(
        origins[1],
        Origin {
            kind: OriginKind::Workspace,
            name: "mybook".to_owned(),
            dir: ws.path().to_path_buf(),
            manifest: ws.path().join("functions").join("manifest.lua"),
        }
    );
    assert!(select(root.path(), ws.path(), "mybook", &Settings::defaults()).is_ok());
}

#[test]
fn the_settings_choose_the_origins_in_chain_order() {
    let root = root();
    let ws = tempfile::tempdir().unwrap();
    make(root.path(), "crawlers", "readnovelfull", "manifest.lua");
    make(root.path(), "adapters", "vi-VN", "manifest.lua");
    make(root.path(), "packs", "common", "manifest.lua");
    make(root.path(), "packs", "xianxia", "manifest.lua");
    make(root.path(), "engines", "vieneu", "model.lua");
    let mut settings = Settings::defaults();
    settings
        .set("crawl.crawler", serde_json::json!("readnovelfull"))
        .unwrap();
    settings
        .set("language.target", serde_json::json!("vi-VN"))
        .unwrap();
    settings
        .set(
            "casting.voice_packs",
            serde_json::json!(["xianxia", "common"]),
        )
        .unwrap();
    settings
        .set("models.engine", serde_json::json!("vieneu"))
        .unwrap();
    let origins = select(root.path(), ws.path(), "mybook", &settings).unwrap();
    let listed: Vec<(OriginKind, &str)> =
        origins.iter().map(|o| (o.kind, o.name.as_str())).collect();
    assert_eq!(
        listed,
        [
            (OriginKind::Core, "core"),
            (OriginKind::Crawler, "readnovelfull"),
            (OriginKind::Adapter, "vi-VN"),
            (OriginKind::Pack, "xianxia"),
            (OriginKind::Pack, "common"),
            (OriginKind::Model, "vieneu"),
            (OriginKind::Workspace, "mybook"),
        ]
    );
    assert_eq!(
        origins[5].manifest,
        root.path().join("engines").join("vieneu").join("model.lua")
    );
    // The kinds are ordered as the chain runs.
    let mut kinds: Vec<OriginKind> = origins.iter().map(|o| o.kind).collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(
        kinds.iter().map(|k| k.id_prefix()).collect::<Vec<_>>(),
        ["core", "crawler", "adapter", "pack", "model", "workspace"]
    );
    // A name given alone or in a list is the same.
    let mut one = Settings::defaults();
    one.set("casting.voice_packs", serde_json::json!("xianxia"))
        .unwrap();
    let a = select(root.path(), ws.path(), "mybook", &one).unwrap();
    let mut two = Settings::defaults();
    two.set("casting.voice_packs", serde_json::json!(["xianxia"]))
        .unwrap();
    assert_eq!(a, select(root.path(), ws.path(), "mybook", &two).unwrap());
}

#[test]
fn a_named_origin_that_is_not_there_is_an_error_and_the_workspace_may_be_empty() {
    let root = root();
    let ws = tempfile::tempdir().unwrap();
    let mut settings = Settings::defaults();
    settings
        .set("language.target", serde_json::json!("vi-VN"))
        .unwrap();
    let err = select(root.path(), ws.path(), "mybook", &settings)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!(
            "no adapter manifest at {}, though a setting names \"vi-VN\"",
            root.path()
                .join("adapters")
                .join("vi-VN")
                .join("manifest.lua")
                .display()
        )),
        "{err}"
    );
    std::fs::remove_file(root.path().join("core").join("manifest.lua")).unwrap();
    let mut plain = Settings::defaults();
    plain.set("language.target", serde_json::json!("")).unwrap();
    let err = select(root.path(), ws.path(), "mybook", &plain)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no core manifest at"), "{err}");
    let mut bad = Settings::defaults();
    bad.set("models.engine", serde_json::json!(7)).unwrap();
    let err = select(root.path(), ws.path(), "mybook", &bad)
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "the setting models.engine holds a name, or a list of names"
    );
}
