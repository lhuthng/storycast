use super::*;
use crate::lua::{Limits, Vm};

#[test]
fn html_select_and_chapter_id_are_in_every_vm() {
    let vm = Vm::new(Limits::default()).unwrap();
    globals(&vm).unwrap();
    let chunk = vm
        .load(
            "use",
            r#"
            local row = html.select("<a href='/s/b/2' title='Hai'>Hai</a>", "a")[1]
            return { text = row.text, href = row.attrs.href, title = row.attrs.title,
                     none = row.attrs.class, id = chapter_id("https://e.com/1"),
                     next = url_join("https://e.com/s/b?cpage=1", "/s/c?cpage=2#ch") }
            "#,
        )
        .unwrap();
    let back = vm.call(&chunk, vec![]).unwrap().unwrap();
    let back = vm.from_lua(&back).unwrap();
    assert_eq!(back["text"], "Hai");
    assert_eq!(back["next"], "https://e.com/s/c?cpage=2#ch");
    assert_eq!(back["href"], "/s/b/2");
    assert_eq!(back["title"], "Hai");
    assert_eq!(
        back["id"],
        ChapterId::from_url("https://e.com/1").to_string()
    );
    assert!(back.get("none").is_none(), "{back}");
}

#[test]
fn an_undeclared_host_call_says_what_to_declare() {
    let vm = Vm::new(Limits::default()).unwrap();
    let sealed = sealed(&vm, "crawler:tiny/fetch", "http").unwrap();
    let chunk = vm
        .load("take", "return function(t) return t.get end")
        .unwrap();
    let take = match vm.call(&chunk, vec![]).unwrap().unwrap() {
        LuaValue::Function(take) => take,
        _ => unreachable!("a function"),
    };
    let err = take.call::<LuaValue>(sealed).unwrap_err().to_string();
    assert!(
        err.contains("crawler:tiny/fetch: ctx.http.get needs `http = true` in the module"),
        "{err}"
    );
}
