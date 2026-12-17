use super::*;
use crate::crawl::{CrawlIndex, Discovered, DiscoveredChapter};

fn chapter(n: u32, section: &str, title: &str) -> DiscoveredChapter {
    DiscoveredChapter {
        n,
        url: Some(format!("https://x/{n}")),
        title: title.into(),
        section: section.into(),
        absent: false,
    }
}

fn sectioned() -> CrawlIndex {
    let chapters = vec![
        chapter(1, "Prologue", "Prologue 1 - The Road"),
        chapter(2, "Volume 1 - A New Season", "Chapter 1 - The Lantern"),
        chapter(
            3,
            "Volume 1 - A New Season",
            "Interlude 1 - Her Loyal Subject",
        ),
        chapter(4, "Volume 1 - A New Season", "Chapter 2 - The Road"),
        chapter(5, "Volume 2 - The City", "Chapter 1 - The Gate"),
        chapter(6, "Extra", "Extra 1 - A Brief Aside"),
    ];
    CrawlIndex::from_discovered(
        &Discovered {
            chapters,
            total: Some(6),
        },
        1,
        6,
        "h",
    )
}

#[test]
fn a_flat_index_has_no_outline() {
    let flat = CrawlIndex::from_template("https://x/{n}", 1, 3, "h");
    assert!(Outline::from_index(&flat).unwrap().is_none());
}

#[test]
fn sections_keep_repeated_site_numbers_but_give_each_item_a_short_key() {
    let outline = Outline::from_index(&sectioned()).unwrap().unwrap();
    assert_eq!(outline.sections.len(), 4);
    assert_eq!(
        outline.chapters[&1].key, "s01-01",
        "Prologue is the first section"
    );
    assert_eq!(
        outline.chapters[&3].key, "s02-02",
        "the interlude is a reading item, not a chapter number"
    );
    assert_eq!(outline.chapters[&4].key, "s02-03");
    assert_eq!(outline.chapters[&5].key, "s03-01");
    assert_eq!(outline.sections[1].title, "Volume 1 - A New Season");
    assert_eq!(
        (outline.sections[1].first, outline.sections[1].last),
        (2, 4)
    );
}

#[test]
fn section_paths_and_output_use_the_short_key_and_flat_paths_do_not_change() {
    let root = std::env::temp_dir().join(format!("bm-outline-paths-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let layout = crate::Layout::new(&root);
    let outline = Outline::from_index(&sectioned()).unwrap().unwrap();
    outline.save_checked(&layout).unwrap();

    assert_eq!(layout.chapter_txt(3), layout.chapters().join("s02-02.txt"));
    assert_eq!(layout.script(3), layout.script_dir().join("s02-02.json"));
    assert_eq!(layout.plan(3), layout.render_dir().join("s02-02.json"));
    assert_eq!(
        layout.final_mp3(4),
        layout.output().join("S02-03 - Chapter 2 - The Road.mp3")
    );
    assert_eq!(crate::paths::chapter_of(&layout.script(3)), Some(3));

    std::fs::create_dir_all(layout.script_dir()).unwrap();
    std::fs::write(layout.script(3), "{}").unwrap();
    assert_eq!(layout.script_chapters(), vec![3]);
    assert_eq!(layout.scripts(), vec![layout.script(3)]);

    let flat_root = root.join("flat");
    let flat = crate::Layout::new(&flat_root);
    assert_eq!(flat.chapter_txt(3), flat.chapters().join("ch03.txt"));
    assert_eq!(flat.script(3), flat.script_dir().join("03.json"));
    assert_eq!(flat.plan(3), flat.render_dir().join("03.json"));
    assert_eq!(
        flat.final_mp3(3),
        flat.output().join("Ch.3 - Chapter 3.mp3")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_changed_section_order_is_refused_rather_than_moving_a_chapter() {
    let root = std::env::temp_dir().join(format!("bm-outline-guard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let layout = crate::Layout::new(&root);
    Outline::from_index(&sectioned())
        .unwrap()
        .unwrap()
        .save_checked(&layout)
        .unwrap();

    // One chapter inserted at the start of Volume 1 shifts every later n.
    // The key at n=2 would still be s02-01, but it now names another page.
    let mut chapters = vec![
        chapter(1, "Prologue", "Prologue 1 - The Road"),
        DiscoveredChapter {
            n: 2,
            url: Some("https://x/inserted".into()),
            title: "Chapter 0 - A New Opening".into(),
            section: "Volume 1 - A New Season".into(),
            absent: false,
        },
    ];
    for (&n, old) in sectioned().chapters().iter().skip(1) {
        chapters.push(DiscoveredChapter {
            n: n + 1,
            url: old.url.clone(),
            title: old.title.clone(),
            section: old.section.clone(),
            absent: old.absent,
        });
    }
    let shifted = CrawlIndex::from_discovered(
        &Discovered {
            chapters,
            total: Some(7),
        },
        1,
        7,
        "h2",
    );
    let err = Outline::from_index(&shifted)
        .unwrap()
        .unwrap()
        .save_checked(&layout)
        .unwrap_err()
        .to_string();
    assert!(err.contains("structure changed"), "{err}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn appending_a_chapter_keeps_the_old_keys_and_a_flat_change_is_refused() {
    let root = std::env::temp_dir().join(format!("bm-outline-append-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let layout = crate::Layout::new(&root);
    Outline::from_index(&sectioned())
        .unwrap()
        .unwrap()
        .save_checked(&layout)
        .unwrap();

    let mut index = sectioned();
    index.chapters.insert(
        7,
        crate::crawl::index::Chapter {
            url: Some("https://x/7".into()),
            title: "Extra 2 - Another Aside".into(),
            section: "Extra".into(),
            absent: false,
        },
    );
    index.total = Some(7);
    let outline = Outline::from_index(&index).unwrap().unwrap();
    assert!(outline.save_checked(&layout).unwrap());
    assert_eq!(outline.chapters[&1].key, "s01-01");
    assert_eq!(outline.chapters[&7].key, "s04-02");

    let err = Outline::ensure_flat(&layout).unwrap_err().to_string();
    assert!(err.contains("new index is flat"), "{err}");
    let _ = std::fs::remove_dir_all(&root);
}
