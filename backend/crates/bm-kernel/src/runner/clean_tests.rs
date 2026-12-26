use super::*;
use crate::contracts::{CrawlResult, SourceText};
use crate::ids::ChapterId;
use crate::testkit::{text_of, unit, Rig};

fn clean_result(title: &str, language: &str, text: &str) -> SourceText {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", title, text);
    if language != "en" {
        let mut ws = crate::workspace::Workspace::open(rig.root.path(), "mybook").unwrap();
        ws.seed(
            StepId::CrawlExtract,
            &unit(id),
            &CrawlResult {
                chapter: id,
                url: "https://e.com/1".to_owned(),
                title: title.to_owned(),
                text: text.to_owned(),
                language: language.to_owned(),
            },
        )
        .unwrap();
    }
    let (mut ws, chain) = rig.open();
    let mut runner = Runner::new(&mut ws, &chain).unwrap();
    assert_eq!(
        runner.run(StepId::CrawlClean, &unit(id)).unwrap(),
        Outcome::Next
    );
    text_of(&rig, id).unwrap()
}

fn cleaned(text: &str) -> Vec<String> {
    clean_result("T", "en", text).paragraphs
}

#[test]
fn a_first_paragraph_that_repeats_the_title_is_dropped() {
    assert_eq!(
        clean_result(
            "Prologue 1 – The Return",
            "en",
            "Prologue 1 – The Return\n\nOn that day."
        )
        .paragraphs,
        ["On that day."]
    );
    assert_eq!(
        clean_result("Prologue 1", "en", "Prologue 2\n\nBody.").paragraphs,
        ["Prologue 2", "Body."]
    );
}

fn result(title: &str, language: &str, text: &str) -> SourceText {
    clean_result(title, language, text)
}

#[test]
fn a_chapter_becomes_paragraphs_with_its_id_and_language() {
    let out = clean_result("  Chương 81\u{200b} ", " en ", "One.\r\n\r\nTwo.");
    assert_eq!(out.chapter, ChapterId::from_url("https://e.com/1"));
    assert_eq!(out.title, "Chương 81");
    assert_eq!(out.language, "en");
    assert_eq!(out.paragraphs, ["One.", "Two."]);
    assert!(clean_result("T", "en", " \n\n. . .\n\n")
        .paragraphs
        .is_empty());
}

#[test]
fn entities_are_decoded_and_a_bare_ampersand_stays() {
    assert_eq!(
        cleaned("a &amp; b &lt;c&gt; &quot;d&quot;"),
        ["a & b <c> \"d\""]
    );
    assert_eq!(cleaned("&#x27;két&#x27; một tiếng"), ["'két' một tiếng"]);
    assert_eq!(cleaned("&#39;hắn&#39; nói"), ["'hắn' nói"]);
    assert_eq!(cleaned("&#X41;&#65;"), ["AA"]);
    assert_eq!(cleaned("100% &nbsp;ok"), ["100%  ok"]);
    assert_eq!(cleaned("bare & ampersand"), ["bare & ampersand"]);
    assert_eq!(cleaned("a & b; c"), ["a & b; c"]);
    assert_eq!(
        cleaned("&#xZZ; &#999999999; a&b"),
        ["&#xZZ; &#999999999; a&b"]
    );
    assert_eq!(result("&quot;Ừm&quot;", "en", "").title, "\"Ừm\"");
}

#[test]
fn decorative_marks_go_and_real_diacritics_stay() {
    assert_eq!(
        cleaned("I became a r\u{0332}a\u{0332}pe\u{0332} victim.\u{200b}"),
        ["I became a rape victim."]
    );
    assert_eq!(
        cleaned("Tiếng Việt a\u{0323} preserved."),
        ["Tiếng Việt a\u{0323} preserved."]
    );
}

#[test]
fn the_boundary_tidies_shape_and_leaves_site_words_alone() {
    assert_eq!(
        cleaned(
            "  Chương 81: Liền phòng ngự  \r\n\r\n\nCánh cửa k&#x27;két&#x27; một tiếng.\r\n\r\n"
        ),
        ["Chương 81: Liền phòng ngự", "Cánh cửa k'két' một tiếng."]
    );
    let furniture = [
        "81. Chương 81: Liền phòng ngự",
        "Cài đặt đọc",
        "Truyện đã hoàn thành",
        "PS: sẽ cập nhật sau.",
        "Đọc online tại Storya",
    ];
    assert_eq!(cleaned(&furniture.join("\n\n")), furniture);
}

#[test]
fn superscript_footnote_digits_are_stripped() {
    assert_eq!(
        cleaned("Footnote¹ here. Two² three³. Last⁴⁵⁶⁷⁸⁹⁰."),
        ["Footnote here. Two three. Last."]
    );
    assert_eq!(result("Title¹", "en", "").title, "Title");
}

#[test]
fn japanese_quote_brackets_become_curly_quotes() {
    assert_eq!(
        cleaned("「おはよう」と『元気？』"),
        ["“おはよう”と“元気？”"]
    );
}

#[test]
fn a_spaced_end_mark_run_folds_into_one_mark_of_each_kind() {
    assert_eq!(cleaned("Vậy thì. . ."), ["Vậy thì…"]);
    assert_eq!(cleaned("ngươi đây là. . . ?"), ["ngươi đây là…?"]);
    assert_eq!(cleaned("Rắn. . . Xà Vương! ! ! ?"), ["Rắn… Xà Vương!?"]);
    assert_eq!(cleaned("hắn đảo mắt. . ."), ["hắn đảo mắt…"]);
    assert_eq!(
        cleaned("Hắn dừng... thật?! 3.5 triệu đồng. Xong!"),
        ["Hắn dừng... thật?! 3.5 triệu đồng. Xong!"]
    );
    assert_eq!(cleaned("là. . . ? . !"), ["là…?!"]);
    assert_eq!(cleaned("là. . . Xong. . ."), ["là… Xong…"]);
    let once = cleaned("là. . . ?")[0].clone();
    assert_eq!(cleaned(&once), ["là…?"], "the fold is idempotent");
}

#[test]
fn a_paragraph_of_only_end_marks_is_dropped_and_a_rule_is_kept() {
    assert_eq!(
        cleaned("Câu một.\n\n. . .\n\nCâu hai."),
        ["Câu một.", "Câu hai."]
    );
    assert_eq!(
        cleaned("Câu một.\n\n...\n\nCâu hai."),
        ["Câu một.", "Câu hai."]
    );
    assert_eq!(
        cleaned("Câu một.\n\n───\n\nCâu hai."),
        ["Câu một.", "───", "Câu hai."]
    );
}
