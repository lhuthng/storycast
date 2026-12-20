use super::*;

const PAGE: &str = r#"<html><body><h1>Một cuốn</h1>
<ol><li id="ch-2"><a href="/s/b/hai"><span>2</span><span>Hai</span></a></li>
<li id="ch-1"><a href="/s/b/mot"><span>1</span><span>Một</span></a></li></ol>
<nav aria-label="Trang"><a href="/s/b?cpage=1#chapters">1</a><a rel="next" href="/s/b?cpage=2#chapters">Sau</a></nav>
<article><header><p>Chương 1</p><h1>  Một   ngày </h1></header>
<div class="reader-content"><p>Dòng <b>đầu</b>.<br>xit</p><p>Dòng   hai.</p><!-- c --></div></article>
</body></html>"#;

#[test]
fn select_finds_text_attributes_and_html() {
    let title = &select(PAGE, "h1").unwrap()[0];
    assert_eq!(title.text, "Một cuốn");
    assert!(title.attrs.is_empty());
    assert_eq!(title.html, "<h1>Một cuốn</h1>");
    let rows = select(PAGE, "li a").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].attrs["href"], "/s/b/mot");
    assert_eq!(
        rows[1].html,
        r#"<a href="/s/b/mot"><span>1</span><span>Một</span></a>"#
    );
}

#[test]
fn text_breaks_at_blocks_and_folds_whitespace() {
    assert_eq!(
        select(PAGE, "article header h1").unwrap()[0].text,
        "Một ngày"
    );
    assert_eq!(
        select(PAGE, ".reader-content").unwrap()[0].text,
        "Dòng đầu.\nxit\nDòng hai."
    );
    assert_eq!(
        select(PAGE, ".reader-content p").unwrap()[1].text,
        "Dòng hai."
    );
    // A page may keep a whole chapter in one `<p>`, one line of prose per line of source.
    let one = r#"<div class="reader-content"><p>Dòng một.

  Dòng   hai.
Dòng ba.</p></div>"#;
    assert_eq!(
        select(one, ".reader-content p").unwrap()[0].text,
        "Dòng một.\nDòng hai.\nDòng ba."
    );
}

#[test]
fn a_bad_selector_is_an_error() {
    let err = select(PAGE, "a[").unwrap_err();
    assert!(err.starts_with("\"a[\" is not a CSS selector: "), "{err}");
}

#[test]
fn the_storya_shapes_find_rows_pages_and_prose() {
    assert_eq!(select(PAGE, "ol li a[href]").unwrap().len(), 2);
    let pages = select(PAGE, "nav[aria-label='Trang'] a[href*='?cpage=']").unwrap();
    assert_eq!(pages.len(), 2);
    let next = select(PAGE, "nav a[rel='next']").unwrap();
    assert_eq!(next[0].attrs["href"], "/s/b?cpage=2#chapters");
    assert_eq!(
        select(PAGE, "article .reader-content > p").unwrap().len(),
        2
    );
}
