use super::*;

fn word(w: &str) -> Lexeme {
    Lexeme::Word(w.to_owned())
}

fn symbol(s: &str) -> Lexeme {
    Lexeme::Symbol(s.to_owned())
}

#[test]
fn comments_and_whitespace_leave_no_trace() {
    let plain = tokens("return { pre = function(ctx, x) return x end }").unwrap();
    let commented = tokens(
        "-- the default split\nreturn {  -- trailing\n  pre = function(ctx, x)\n    --[[ inner ]] return x end } --[==[ long\ncomment ]] still ]==]",
    ).unwrap();
    assert_eq!(commented, plain);
}

#[test]
fn a_string_keeps_its_bytes_however_it_is_written() {
    let text = |t: &[u8]| vec![Lexeme::Text(t.to_vec())];
    assert_eq!(tokens(r#""a -- b""#).unwrap(), text(b"a -- b"));
    assert_eq!(
        tokens("\"a\nb\"").unwrap_err(),
        "a string that runs past the end of its line"
    );
    assert_eq!(tokens("'it\\'s'").unwrap(), text(b"it's"));
    assert_eq!(tokens(r#""\65\x41A""#).unwrap(), text(b"AAA"));
    assert_eq!(tokens(r#""\u{1F600}""#).unwrap(), text("😀".as_bytes()));
    assert_eq!(tokens("[[abc]]").unwrap(), text(b"abc"));
    assert_eq!(tokens("[=[a]]b]=]").unwrap(), text(b"a]]b"));
    assert_eq!(tokens("[[\nabc]]").unwrap(), text(b"abc"));
    assert_eq!(tokens("[[\r\nabc]]").unwrap(), text(b"abc"));
    assert_eq!(tokens("[==[\nabc]==]").unwrap(), text(b"abc"));
    assert_eq!(tokens("\"a\\z\n   b\"").unwrap(), text(b"ab"));
    assert_eq!(tokens("\"a\\\nb\"").unwrap(), text(b"a\nb"));
}

#[test]
fn numbers_and_symbols_split_the_way_lua_reads_them() {
    assert_eq!(
        tokens("1 .. 2").unwrap(),
        vec![
            Lexeme::Number("1".to_owned()),
            symbol(".."),
            Lexeme::Number("2".to_owned())
        ]
    );
    assert_eq!(
        tokens("3.5e-2 0x1FP4 0xA.8p+2").unwrap(),
        ["3.5e-2", "0x1FP4", "0xA.8p+2"].map(|n| Lexeme::Number(n.to_owned()))
    );
    assert_eq!(
        tokens("a<<b ~= c :: d ... x.y[1]").unwrap(),
        [
            word("a"),
            symbol("<<"),
            word("b"),
            symbol("~="),
            word("c"),
            symbol("::"),
            word("d"),
            symbol("..."),
            word("x"),
            symbol("."),
            word("y"),
            symbol("["),
            Lexeme::Number("1".to_owned()),
            symbol("]"),
        ]
    );
    assert_eq!(
        tokens("12abc").unwrap(),
        vec![Lexeme::Number("12".to_owned()), word("abc")]
    );
    assert_eq!(tokens("").unwrap(), Vec::<Lexeme>::new());
}

#[test]
fn the_hash_follows_the_code_not_the_file() {
    assert_eq!(
        hash("-- v1\nreturn 1").unwrap(),
        hash("return 1  -- v1").unwrap()
    );
    assert_eq!(
        hash("return {\n  pre = function(c, x) return x end\n}").unwrap(),
        hash("return { pre = function(c, x) return x end }").unwrap()
    );
    assert_ne!(hash("return 1").unwrap(), hash("return 2").unwrap());
    assert_ne!(
        hash(r#"return "a""#).unwrap(),
        hash(r#"return "b""#).unwrap()
    );
    assert_ne!(
        hash("return { pre = f }").unwrap(),
        hash("return { post = f }").unwrap()
    );
}

#[test]
fn what_lua_cannot_read_is_an_error() {
    for (source, why) in [
        ("\"unterminated", "a string that never ends"),
        ("--[[ never", "a comment that never ends"),
        ("x = [[ never", "a long string that never ends"),
        ("\"a\nb\"", "a string that runs past the end of its line"),
        (r#""\q""#, "an unknown escape, \\q"),
        (r#""\xZZ""#, "an \\x escape needs hex digits"),
        (r#""\u{110000}""#, "a \\u escape outside Unicode"),
        (r#""\999""#, "a decimal escape past 255"),
        ("x = $", "a character Lua does not use, at byte 4"),
    ] {
        assert_eq!(tokens(source).unwrap_err(), why, "{source:?}");
        assert!(hash(source).is_err());
    }
}

#[test]
fn metadata_fields_of_the_returned_table_leave_no_trace() {
    let plain = r#"return { point = "crawl.clean", summary = "a", tags = { "x", "y" }, pre = function(ctx, input) return input end }"#;
    let edited = r#"
-- a new description
return {
  point = "crawl.clean",
  summary = "changed",
  tags = { "other", "words" },
  pre = function(ctx, input) return input end
}
"#;
    assert_eq!(
        hash_stripped(plain, &["summary", "tags"]).unwrap(),
        hash_stripped(edited, &["summary", "tags"]).unwrap()
    );
    assert_ne!(
        hash_stripped(plain, &[]).unwrap(),
        hash_stripped(edited, &[]).unwrap()
    );
    let code = plain.replace("return input end", "return nil end");
    assert_ne!(
        hash_stripped(plain, &["summary", "tags"]).unwrap(),
        hash_stripped(&code, &["summary", "tags"]).unwrap()
    );
    // A summary inside a nested table or a function is code, not metadata.
    let nested = r#"return { point = "crawl.clean", pre = function(ctx, input) local t = { summary = "inner" } return t end }"#;
    let nested_edited = nested.replace("inner", "other");
    assert_ne!(
        hash_stripped(nested, &["summary", "tags"]).unwrap(),
        hash_stripped(&nested_edited, &["summary", "tags"]).unwrap()
    );
}
