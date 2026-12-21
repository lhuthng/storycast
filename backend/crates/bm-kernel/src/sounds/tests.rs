use super::*;
use crate::contracts::{Anchor, Cue, CueKind};
use crate::keys::sha256;
use crate::store::Store;

fn file(hash: &str, duration: f64) -> SoundFile {
    SoundFile {
        hash: sha256(hash.as_bytes()),
        duration,
        looped: true,
        format: "wav".to_owned(),
    }
}

fn entry(id: &str, mode: CueKind, tags: &[&str], files: &[&str]) -> SoundEntry {
    SoundEntry {
        id: id.to_owned(),
        mode,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        negative_tags: Vec::new(),
        files: files.iter().map(|f| file(f, 1.5)).collect(),
        level: None,
        hold: None,
    }
}

fn cue(kind: CueKind, tags: &[&str], negative: &[&str]) -> Cue {
    Cue {
        anchor: Anchor::Start,
        kind,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        negative_tags: negative.iter().map(|t| (*t).to_owned()).collect(),
        hold: None,
        level: None,
    }
}

fn pools(entries: Vec<SoundEntry>) -> SoundPools {
    let mut pools = SoundPools::default();
    for entry in entries {
        pools.add(entry);
    }
    pools
}

fn chapter() -> ChapterId {
    ChapterId::from_url("https://example.com/book/1")
}

#[test]
fn the_matcher_drops_negative_tags_takes_the_most_overlap_and_rolls_among_equals() {
    let mut pools = pools(vec![
        entry("forest", CueKind::Bed, &["forest", "day"], &["forest-1"]),
        entry("woods", CueKind::Bed, &["forest", "day"], &["woods-1"]),
        entry("rain", CueKind::Bed, &["rain", "day"], &["rain-1"]),
        entry("cave", CueKind::Bed, &["cave", "dark"], &["cave-1"]),
        entry("drip", CueKind::Bed, &["cave", "dark", "drip"], &["drip-1"]),
        entry("sword", CueKind::Hit, &["battle", "sword"], &["sword-1"]),
    ]);
    pools.entries.get_mut("woods").unwrap().negative_tags = vec!["cold".to_owned()];

    // The most shared tags win over a single shared tag.
    let one = cue(CueKind::Bed, &["forest", "day"], &[]);
    assert_eq!(
        pools
            .matches(&one, &[], 0)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["forest", "woods"]
    );
    let only_day = cue(CueKind::Bed, &["day", "rain", "rain"], &[]);
    assert_eq!(
        pools
            .matches(&only_day, &[], 0)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["rain"]
    );
    // A negative tag drops the entry that carries it.
    let avoid = cue(CueKind::Bed, &["cave", "dark"], &["drip"]);
    assert_eq!(
        pools
            .matches(&avoid, &[], 0)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["cave"]
    );
    // An entry's own negative tag drops it when the cue asks for that tag.
    let cold = cue(CueKind::Bed, &["forest", "day", "cold"], &[]);
    assert_eq!(
        pools
            .matches(&cold, &[], 0)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["forest"]
    );
    // No shared tag, or a different kind, resolves nothing.
    assert!(pools
        .matches(&cue(CueKind::Bed, &["sword"], &[]), &[], 0)
        .is_empty());
    assert!(pools
        .matches(&cue(CueKind::Hit, &["forest"], &[]), &[], 0)
        .is_empty());

    // A tie rolls by seed; equal calls pick the same entry and file.
    let a = pools.choose(chapter(), 1, &one, &[], 0, &[]).unwrap();
    let b = pools.choose(chapter(), 1, &one, &[], 0, &[]).unwrap();
    assert_eq!(a.0.id, b.0.id);
    assert_eq!(a.1.hash, b.1.hash);
    assert!(["forest", "woods"].contains(&a.0.id.as_str()));
}

#[test]
fn variety_excludes_recent_sounds_and_relaxes_when_nothing_is_left() {
    let pool = pools(vec![
        entry("forest", CueKind::Bed, &["forest"], &["forest-1"]),
        entry("woods", CueKind::Bed, &["forest"], &["woods-1"]),
    ]);
    let one = cue(CueKind::Bed, &["forest"], &[]);
    // With window 1 and forest just used, only woods remains.
    let recent = vec!["forest".to_owned()];
    assert_eq!(
        pool.matches(&one, &recent, 1)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["woods"]
    );
    // Only the last window cues exclude: with [forest, woods] and window 1,
    // woods is recent and forest is allowed again.
    let old = vec!["forest".to_owned(), "woods".to_owned()];
    assert_eq!(
        pool.matches(&one, &old, 1)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["forest"]
    );
    // With window 2 both are recent, so variety relaxes rather than empty.
    assert_eq!(pool.matches(&one, &old, 2).len(), 2);
    // Window 0 does not exclude.
    assert_eq!(pool.matches(&one, &recent, 0).len(), 2);
    // A lone sound is not left empty by variety: the rule relaxes.
    let lone = pools(vec![entry(
        "forest",
        CueKind::Bed,
        &["forest"],
        &["forest-1"],
    )]);
    assert_eq!(
        lone.matches(&one, &recent, 3)
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["forest"]
    );
}

#[test]
fn the_pool_seed_depends_on_chapter_position_and_tags() {
    let base = cue(CueKind::Bed, &["forest", "day"], &[]);
    let s = seed(chapter(), 1, &base);
    assert_eq!(s, seed(chapter(), 1, &base));
    assert_ne!(s, seed(chapter(), 2, &base));
    assert_ne!(
        s,
        seed(ChapterId::from_url("https://example.com/book/2"), 1, &base)
    );
    assert_ne!(s, seed(chapter(), 1, &cue(CueKind::Bed, &["forest"], &[])));
    assert_ne!(
        s,
        seed(chapter(), 1, &cue(CueKind::Hit, &["forest", "day"], &[]))
    );
}

#[test]
fn the_pools_key_covers_the_entries_and_a_later_id_wins() {
    let mut pools = pools(vec![entry("forest", CueKind::Bed, &["forest"], &["a"])]);
    let before = pools.key();
    pools.add(entry("rain", CueKind::Bed, &["rain"], &["b"]));
    assert_ne!(before, pools.key());
    let mut replaced = pools.clone();
    replaced.add(entry("forest", CueKind::Bed, &["forest", "night"], &["a"]));
    assert_ne!(pools.key(), replaced.key());
    assert_eq!(replaced.len(), 2);
    assert_eq!(replaced.entries().next().unwrap().id, "forest");
    assert_eq!(replaced.entries().next().unwrap().tags, ["forest", "night"]);
}

#[test]
fn a_pool_entry_is_checked_and_read() {
    let hash = sha256(b"clip");
    let good = serde_json::json!({
        "id": "forest",
        "mode": "bed",
        "tags": ["forest", "day"],
        "files": [{ "hash": hash.to_string(), "duration": 2.5 }],
    });
    let parsed = parse_entry(1, &good).unwrap();
    assert_eq!(parsed.mode, CueKind::Bed);
    assert_eq!(parsed.files[0].hash, hash);
    assert_eq!(parsed.files[0].format, "wav");
    assert!(parsed.files[0].looped);
    assert!(parsed.level.is_none());
    for (bad, why) in [
        (
            serde_json::json!({ "id": "", "mode": "bed", "files": [] }),
            "`id` is a non-empty string",
        ),
        (
            serde_json::json!({ "id": "a", "mode": "noise", "files": [] }),
            "`mode` is",
        ),
        (
            serde_json::json!({ "id": "a", "mode": "bed", "tags": [1], "files": [] }),
            "`tags` is a list of tag names",
        ),
        (
            serde_json::json!({ "id": "a", "mode": "bed", "files": [] }),
            "`files` is a non-empty list",
        ),
        (
            serde_json::json!({ "id": "a", "mode": "bed",
                "files": [{ "hash": "abc", "duration": 1 }] }),
            "not a hash, which is 64 hex digits",
        ),
        (
            serde_json::json!({ "id": "a", "mode": "bed",
                "files": [{ "hash": hash.to_string(), "duration": 0 }] }),
            "`duration` is a number above 0",
        ),
    ] {
        let err = parse_entry(2, &bad).unwrap_err();
        assert!(err.starts_with("entry 2:"), "{err}");
        assert!(err.contains(why), "{err}");
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    let files = root.join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join(hash.to_string()), b"clip").unwrap();
    let mut with_root = pools(vec![parsed]);
    with_root.add_root(root.clone());
    assert_eq!(with_root.read_asset(&hash).unwrap(), b"clip");
    assert_eq!(
        with_root.cue_vocab()["bed"]["tags"],
        serde_json::json!(["day", "forest"])
    );
    assert_eq!(with_root.cue_vocab()["hit"]["tags"], serde_json::json!([]));
    assert_eq!(
        with_root.cue_vocab()["all"]["tags"],
        serde_json::json!(["day", "forest"])
    );
    assert_eq!(
        with_root.vocabulary().into_iter().collect::<Vec<_>>(),
        ["day", "forest"]
    );

    // Bad bytes are refused, and a missing hash is named.
    std::fs::write(files.join(hash.to_string()), b"tampered").unwrap();
    let err = with_root.read_asset(&hash).unwrap_err();
    assert!(
        err.contains("sound asset") && err.contains(", not "),
        "{err}"
    );
    let missing = sha256(b"missing");
    let err = with_root.read_asset(&missing).unwrap_err();
    assert!(err.contains(&missing.to_string()), "{err}");

    // Preparing stores the verified bytes as an audio blob.
    std::fs::write(files.join(hash.to_string()), b"clip").unwrap();
    let store = Store::open(&dir.path().join("store"));
    let take = with_root
        .prepare(
            &store,
            chapter(),
            2,
            &with_root.entries().next().unwrap().files[0],
        )
        .unwrap();
    assert_eq!(
        take.take.id,
        TakeId::Sound {
            chapter: chapter(),
            cue: 2
        }
    );
    assert_eq!(take.take.format, "wav");
    assert_eq!(take.take.duration, 2.5);
    assert_eq!(take.asset, hash);
    assert_eq!(take.level, 1.0);
    assert_eq!(take.hold, None);
    assert!(take.looped);
    assert_eq!(take.take.audio.kind, BlobKind::Audio);
    assert_eq!(store.get(BlobKind::Audio, &hash).unwrap(), b"clip");
    assert_eq!(
        take_unit(chapter(), 2).to_string(),
        format!("take {}#s2", chapter())
    );
}

#[test]
fn packs_load_in_order_merge_by_id_and_report_bad_entries_and_assets() {
    let rig = crate::testkit::Rig::new();
    let base_hash = sha256(b"base-forest");
    let base = format!(
        "return {{ {{ id = \"forest\", mode = \"bed\", tags = {{ \"forest\" }}, files = {{ {{ hash = \"{base_hash}\", duration = 2 }} }} }} }}\n"
    );
    let base_file = format!("assets/files/{base_hash}");
    rig.pack(
        "base",
        &[
            ("assets/sounds.lua", base.as_str()),
            (base_file.as_str(), "base-forest"),
        ],
    );
    let extend_hash = sha256(b"extend-forest");
    let rain_hash = sha256(b"rain");
    let extend = format!(
        "return {{\n  {{ id = \"forest\", mode = \"bed\", tags = {{ \"forest\", \"night\" }}, negative_tags = {{ \"wet\" }}, files = {{ {{ hash = \"{extend_hash}\", duration = 3, looped = false }} }} }},\n  {{ id = \"rain\", mode = \"bed\", tags = {{ \"rain\" }}, files = {{ {{ hash = \"{rain_hash}\", duration = 4 }} }} }},\n}}\n"
    );
    let extend_file = format!("assets/files/{extend_hash}");
    let rain_file = format!("assets/files/{rain_hash}");
    rig.pack(
        "extend",
        &[
            ("assets/sounds.lua", extend.as_str()),
            (extend_file.as_str(), "extend-forest"),
            (rain_file.as_str(), "rain"),
        ],
    );
    rig.setting("casting.voice_packs", json!(["base", "extend"]));
    let (_, pool) = rig.open();
    let sounds = pool.sounds();
    assert_eq!(sounds.len(), 2);
    assert_eq!(sounds.roots().len(), 2);
    let forest = sounds.entries().find(|entry| entry.id == "forest").unwrap();
    assert_eq!(forest.tags, ["forest", "night"]);
    assert_eq!(forest.negative_tags, ["wet"]);
    assert_eq!(forest.files[0].hash, extend_hash);
    assert!(!forest.files[0].looped);
    assert!(sounds.entries().any(|entry| entry.id == "rain"));
    assert_eq!(
        sounds.vocabulary().into_iter().collect::<Vec<_>>(),
        ["forest", "night", "rain", "wet"]
    );
    let vocab = pool.vocab_for_call();
    assert_eq!(
        vocab["cue"]["bed"]["tags"],
        json!(["forest", "night", "rain"])
    );
    assert_eq!(vocab["cue"]["hit"]["tags"], json!([]));
    assert_eq!(vocab["cue"]["music"]["tags"], json!([]));
    assert_eq!(
        vocab["cue"]["all"]["tags"],
        json!(["forest", "night", "rain", "wet"])
    );
    assert_eq!(sounds.read_asset(&extend_hash).unwrap(), b"extend-forest");
    // The later pack's root is searched first; the base file is still found by its hash.
    assert_eq!(sounds.read_asset(&base_hash).unwrap(), b"base-forest");
    let at = rig
        .root
        .path()
        .join("origins/packs/extend/assets/files")
        .join(extend_hash.to_string());
    std::fs::write(&at, b"tampered").unwrap();
    let err = sounds.read_asset(&extend_hash).unwrap_err();
    assert!(err.contains(&extend_hash.to_string()), "{err}");

    // A bad entry names the file and the entry position.
    let rig = crate::testkit::Rig::new();
    rig.pack(
        "bad",
        &[(
            "assets/sounds.lua",
            "return { { id = \"forest\", mode = \"noise\", files = {} } }\n",
        )],
    );
    rig.setting("casting.voice_packs", json!(["bad"]));
    let err =
        crate::runner::schedule::open(rig.root.path(), &rig.root.path().join("origins"), "mybook")
            .unwrap_err();
    let err = format!("{err:#}");
    assert!(err.contains("assets/sounds.lua"), "{err}");
    assert!(err.contains("entry 1"), "{err}");
    assert!(err.contains("`mode`"), "{err}");

    // A named assets folder that is missing names the manifest.
    let rig = crate::testkit::Rig::new();
    let dir = rig.root.path().join("origins/packs/broken");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.lua"),
        "return { name = \"broken\", version = \"1.0.0\", assets = \"nope/\", functions = {} }\n",
    )
    .unwrap();
    rig.setting("casting.voice_packs", json!(["broken"]));
    let err =
        crate::runner::schedule::open(rig.root.path(), &rig.root.path().join("origins"), "mybook")
            .unwrap_err();
    let err = format!("{err:#}");
    assert!(err.contains("manifest.lua"), "{err}");
    assert!(err.contains("assets folder"), "{err}");
}
