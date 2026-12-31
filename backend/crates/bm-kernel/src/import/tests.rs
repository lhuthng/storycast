use super::*;
use std::io::Write;
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn write_synthetic_epub(path: &Path, nested_toc: bool) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("META-INF/container.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?>
        <container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
          <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
        </container>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/content.opf", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="utf-8"?>
        <package xmlns="http://www.idpf.org/2007/opf" version="3.0">
          <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
            <dc:title>Clockwork Valley</dc:title>
            <dc:language>en-US</dc:language>
          </metadata>
          <manifest>
            <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
            <item id="cov" href="cover.xhtml" media-type="application/xhtml+xml"/>
            <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
            <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
          </manifest>
          <spine>
            <itemref idref="cov"/>
            <itemref idref="ch1"/>
            <itemref idref="ch2"/>
          </spine>
        </package>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/nav.xhtml", opts).unwrap();
    let nav = if nested_toc {
        r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
        <nav epub:type="toc"><ol>
          <li><span>Volume 1</span><ol>
            <li><a href="ch1.xhtml">Prologue: Gears</a></li>
            <li><a href="ch2.xhtml">Chapter 1: Steam</a></li>
          </ol></li>
        </ol></nav></body></html>"#
    } else {
        r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
        <nav epub:type="toc"><ol>
          <li><a href="ch1.xhtml">Prologue: Gears</a></li>
          <li><a href="ch2.xhtml">Chapter 1: Steam</a></li>
        </ol></nav></body></html>"#
    };
    zip.write_all(nav.as_bytes()).unwrap();

    zip.start_file("OEBPS/cover.xhtml", opts).unwrap();
    zip.write_all(b"<html><body><h1>Cover</h1><p>Copyright 2026.</p></body></html>")
        .unwrap();

    let filler = "The brass clock ticked steadily across the quiet valley as rain fell on the stone roof. ".repeat(8);
    zip.start_file("OEBPS/ch1.xhtml", opts).unwrap();
    zip.write_all(format!("<html><body><h1>Prologue</h1><p>{filler}</p></body></html>").as_bytes())
        .unwrap();

    zip.start_file("OEBPS/ch2.xhtml", opts).unwrap();
    zip.write_all(format!("<html><body><h1>Steam</h1><p>{filler}</p></body></html>").as_bytes())
        .unwrap();

    zip.finish().unwrap();
}

#[test]
fn epub_reads_nested_volumes_and_skips_frontmatter() {
    let dir = TempDir::new().unwrap();
    let epub_path = dir.path().join("clockwork.epub");
    write_synthetic_epub(&epub_path, true);

    let imported = read_local(&epub_path, &ImportOptions::default(), "en-US").unwrap();
    assert_eq!(imported.book.title, "Clockwork Valley");
    assert_eq!(imported.chapters.len(), 2);
    assert_eq!(imported.skipped.len(), 1);
    assert_eq!(imported.book.tree.len(), 1);
    assert_eq!(imported.book.tree[0].kind, NodeKind::Volume);
    assert_eq!(imported.book.tree[0].title, "Volume 1");
    assert_eq!(imported.book.tree[0].children.len(), 2);
    assert_eq!(imported.book.tree[0].children[0].chapter, Some(ChapterKind::Prologue));
}

#[test]
fn epub_granularity_file_merges_short_volume_into_one_chapter() {
    let dir = TempDir::new().unwrap();
    let epub_path = dir.path().join("short_vol.epub");
    write_synthetic_epub(&epub_path, false);

    let opts = ImportOptions {
        granularity: Granularity::File,
        ..Default::default()
    };
    let imported = read_local(&epub_path, &opts, "en-US").unwrap();
    assert_eq!(imported.chapters.len(), 1);
    assert_eq!(imported.book.tree.len(), 1);
    assert_eq!(imported.chapters[0].title, "Clockwork Valley");
}

#[test]
fn markdown_nested_headings_build_volumes_and_strip_formatting() {
    let dir = TempDir::new().unwrap();
    let md = dir.path().join("novel.md");
    let body = "Hello **world** with a [link](https://example.com) and `code`.".repeat(10);
    std::fs::write(
        &md,
        format!("# Volume 1\n## Chapter 1\n{body}\n---\n## Chapter 2\n{body}\n"),
    )
    .unwrap();

    let imported = read_local(&md, &ImportOptions::default(), "en-US").unwrap();
    assert_eq!(imported.book.tree.len(), 1);
    assert_eq!(imported.book.tree[0].kind, NodeKind::Volume);
    assert_eq!(imported.chapters.len(), 2);
    assert!(!imported.chapters[0].text.contains("**"));
    assert!(!imported.chapters[0].text.contains("https://example.com"));
    assert!(imported.chapters[0].text.contains("link"));
}

#[test]
fn folder_natural_sort_orders_ch2_before_ch10() {
    let dir = TempDir::new().unwrap();
    let book_dir = dir.path().join("My_Book");
    std::fs::create_dir(&book_dir).unwrap();
    let body = "Once upon a time in a faraway town there lived a baker. ".repeat(6);
    std::fs::write(book_dir.join("ch10.txt"), &body).unwrap();
    std::fs::write(book_dir.join("ch2.txt"), &body).unwrap();
    std::fs::write(book_dir.join("ch1.txt"), &body).unwrap();

    let imported = read_local(&book_dir, &ImportOptions::default(), "en-US").unwrap();
    let titles: Vec<&str> = imported.chapters.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, vec!["ch1", "ch2", "ch10"]);
}

#[test]
fn import_into_workspace_skips_crawl_steps_and_appends_new_volume() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut ws = Workspace::create(root, "demo").unwrap();

    let v1 = dir.path().join("vol1.epub");
    let v2 = dir.path().join("vol2.epub");
    write_synthetic_epub(&v1, false);
    write_synthetic_epub(&v2, false);

    let s1 = import_into_workspace(
        &mut ws,
        &v1,
        &ImportOptions {
            volume: Some("Volume 1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s1.chapters_total, 2);
    assert_eq!(s1.chapters_written, 2);

    // Re-importing the exact same file is idempotent.
    let s1_again = import_into_workspace(
        &mut ws,
        &v1,
        &ImportOptions {
            volume: Some("Volume 1".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s1_again.chapters_written, 0);

    // Appending a second volume preserves Volume 1 and adds Volume 2.
    let s2 = import_into_workspace(
        &mut ws,
        &v2,
        &ImportOptions {
            volume: Some("Volume 2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s2.chapters_written, 2);

    let book = ws.tree().unwrap();
    assert_eq!(book.tree.len(), 2);
    assert_eq!(book.chapters().len(), 4);

    // Every imported chapter has a current CrawlResult ready for crawl.clean.
    for id in book.chapters() {
        let unit = Unit::Chapter { id };
        assert!(ws.ledger().current("CrawlResult", &unit).is_some());
    }
}
