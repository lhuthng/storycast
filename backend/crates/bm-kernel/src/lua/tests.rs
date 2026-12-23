use super::*;

fn vm() -> Vm {
    Vm::new(Limits::default()).unwrap()
}

/// Runs `source` and returns what it returned.
fn eval(vm: &Vm, source: &str) -> Value {
    let chunk = vm.load("test.lua", source).unwrap();
    let back = vm.call(&chunk, vec![]).unwrap().unwrap();
    vm.from_lua(&back).unwrap()
}

#[test]
fn the_sandbox_removes_the_reach_outside_the_call() {
    let vm = vm();
    assert_eq!(
        eval(
            &vm,
            "return io == nil and os == nil and package == nil and dofile == nil and debug == nil"
        ),
        json!(true)
    );
    assert_eq!(eval(&vm, "return require == nil"), json!(true));
    assert_eq!(
        eval(
            &vm,
            "return type(string.rep) == 'function' and type(table.insert) == 'function' and math.pi > 3"
        ),
        json!(true)
    );
    let err = vm
        .call(&vm.load("clock.lua", "return os.time()").unwrap(), vec![])
        .unwrap_err();
    assert!(
        matches!(err, Fault::Ran(ref m) if m.contains("clock.lua:1")),
        "{err}"
    );
}

#[test]
fn data_round_trips_and_keeps_its_kind() {
    let vm = vm();
    // A `null` in an object is an absent key, so it does not come back.
    let given = json!({ "a": [1, "two", true, null], "b": { "c": null }, "list": [], "map": {} });
    let back = vm.from_lua(&vm.to_lua(&given).unwrap()).unwrap();
    assert_eq!(
        back,
        json!({ "a": [1, "two", true, null], "b": {}, "list": [], "map": {} })
    );
    for value in [
        json!([[], [null], {}]),
        json!(null),
        json!(true),
        json!(7),
        json!(1.5),
        json!("x"),
        json!({ "title": "Mai Lan", "paragraphs": ["Một.", "Hai."] }),
    ] {
        let lua = vm.to_lua(&value).unwrap();
        assert_eq!(vm.from_lua(&lua).unwrap(), value, "{value}");
    }
    assert_eq!(
        eval(&vm, "local t = {} t[1] = 'a' t[2] = 'b' return t"),
        json!(["a", "b"])
    );
    assert_eq!(eval(&vm, "return {}"), json!([]));
    assert_eq!(
        eval(&vm, "return { action = 'next' }"),
        json!({ "action": "next" })
    );
    assert_eq!(
        eval(&vm, "local t = {} t[1.0] = 'one' return t"),
        json!(["one"])
    );
    assert_eq!(eval(&vm, "return '\\65\\x41'"), json!("AA"));
    // What came in may go back out untouched.
    let given = vm
        .to_lua(&json!({ "map": {}, "list": [], "a": [1, null, 3] }))
        .unwrap();
    let back = vm
        .call(
            &vm.load(
                "p.lua",
                "local t = ... return { kept = t.map, again = t.list, same = t.a }",
            )
            .unwrap(),
            vec![given],
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        vm.from_lua(&back).unwrap(),
        json!({ "kept": {}, "again": [], "same": [1, null, 3] })
    );
}

#[test]
fn what_is_not_plain_data_is_refused() {
    let vm = vm();
    for (source, why) in [
        ("return print", "a value of type function"),
        ("local t = {} t[0] = 'zero' return t", "neither a list"),
        (
            "local t = { [1] = 'a', name = 'b' } return t",
            "neither a list",
        ),
        (
            "local t = {} t[1] = 'a' t[3] = 'c' return t",
            "a list with a hole in it",
        ),
        ("return 0 / 0", "a number that is not finite"),
        (
            "local t = {} local at = t for _ = 1, 70 do at[1] = {} at = at[1] end return t",
            "nested deeper than 64 tables",
        ),
    ] {
        let chunk = vm.load("t.lua", source).unwrap();
        let back = vm.call(&chunk, vec![]).unwrap().unwrap();
        let err = vm.from_lua(&back).unwrap_err();
        assert!(
            matches!(err, Fault::Data(ref m) if m.contains(why)),
            "{source}: {err}"
        );
    }
    let small = Vm::new(Limits {
        bytes_out: 32,
        ..Limits::default()
    })
    .unwrap();
    let back = small
        .call(
            &small
                .load("big.lua", "return string.rep('x', 100)")
                .unwrap(),
            vec![],
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        small.from_lua(&back).unwrap_err(),
        Fault::Data("102 bytes returned, past the limit of 32".to_owned())
    );
}

#[test]
fn limits_stop_a_function_that_runs_long_or_grows_large() {
    let quick = Vm::new(Limits {
        time: Duration::from_millis(20),
        ..Limits::default()
    })
    .unwrap();
    let err = quick
        .call(
            &quick.load("loop.lua", "while true do end").unwrap(),
            vec![],
        )
        .unwrap_err();
    assert_eq!(
        err,
        Fault::Ran("the call ran past its time limit".to_owned())
    );
    // The VM is still usable, and the limit is per call.
    let fine = quick.load("fine.lua", "return 1").unwrap();
    assert_eq!(
        quick.call(&fine, vec![]).unwrap(),
        Some(LuaValue::Integer(1))
    );

    let small = Vm::new(Limits {
        memory: 4 << 20,
        ..Limits::default()
    })
    .unwrap();
    let grow = small
        .load(
            "grow.lua",
            "local t = {} for _ = 1, 100000 do t[#t + 1] = string.rep('x', 100) end return #t",
        )
        .unwrap();
    let err = small.call(&grow, vec![]).unwrap_err();
    assert!(
        matches!(err, Fault::Ran(ref m) if m.contains("memory")),
        "{err}"
    );
}

#[test]
fn nothing_returned_is_none_and_errors_name_the_file() {
    let vm = vm();
    for source in ["local x = 1", "return nil", "return"] {
        assert_eq!(
            vm.call(&vm.load("n.lua", source).unwrap(), vec![]).unwrap(),
            None
        );
    }
    let err = vm.load("functions/bad.lua", "return {").unwrap_err();
    assert!(
        matches!(err, Fault::Load(ref m) if m.starts_with("functions/bad.lua: syntax error")),
        "{err}"
    );
    let err = vm
        .call(
            &vm.load("functions/raise.lua", "error('boom')").unwrap(),
            vec![],
        )
        .unwrap_err();
    assert_eq!(err, Fault::Ran("functions/raise.lua:1: boom".to_owned()));
}

#[test]
fn a_context_carries_the_call_and_takes_what_the_functions_say() {
    let vm = vm();
    let said = Rc::new(RefCell::new(Said::default()));
    let context = Context {
        stage: "crawl",
        step: "crawl.clean",
        scope: "chapter",
        unit: "chapter abc",
        part: None,
        attempt: 2,
        params: &json!({ "max": 3 }),
        input: &json!({ "text": "a" }),
        artifacts: &json!({ "CrawlResult": { "text": "a" } }),
        model: &json!(null),
        book: &json!({ "title": "t" }),
        vocab: &json!(null),
        settings: &json!({ "language": { "target": "vi-VN" } }),
        feedback: &["shorter".to_owned()],
        jumps: &Value::Array(Vec::new()),
        seed: 7,
    };
    let make = vm
        .load(
            "f.lua",
            r#"
        return function(ctx)
          ctx.log("one")
          ctx.warn("odd", "something")
          return { step = ctx.step.step, stage = ctx.step.stage, attempt = ctx.step.attempt,
                   unit = ctx.step.unit, scope = ctx.step.scope, max = ctx.params.max,
                   text = ctx.input.text, title = ctx.book.title, seen = ctx.artifacts.CrawlResult.text,
                   target = ctx.settings.language.target, feedback = ctx.feedback[1],
                   a = ctx.rand(), b = ctx.rand(6), list = ctx.list(), object = ctx.object(),
                   part = ctx.step.part, model = ctx.model, vocab = ctx.vocab }
        end"#,
        )
        .unwrap();
    let f = vm.call(&make, vec![]).unwrap().unwrap();
    let f = f.as_function().unwrap();
    let out = vm
        .from_lua(
            &vm.call(f, vec![vm.context(&context, &said).unwrap()])
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    for (field, want) in [
        ("step", json!("crawl.clean")),
        ("stage", json!("crawl")),
        ("attempt", json!(2)),
        ("unit", json!("chapter abc")),
        ("scope", json!("chapter")),
        ("max", json!(3)),
        ("text", json!("a")),
        ("title", json!("t")),
        ("seen", json!("a")),
        ("target", json!("vi-VN")),
        ("feedback", json!("shorter")),
        ("list", json!([])),
        ("object", json!({})),
        ("part", json!(null)),
        ("model", json!(null)),
        ("vocab", json!(null)),
    ] {
        assert_eq!(out[field], want, "{field}");
    }
    let a = out["a"].as_f64().unwrap();
    assert!((0.0..1.0).contains(&a), "{a}");
    assert!(
        (1..=6).contains(&out["b"].as_i64().unwrap()),
        "{}",
        out["b"]
    );
    assert_eq!(said.borrow().logs, ["one"]);
    assert_eq!(
        json!(said.borrow().warnings),
        json!([{ "code": "odd", "text": "something" }])
    );
    // The same seed rolls the same numbers, and another seed others.
    let quiet = Rc::new(RefCell::new(Said::default()));
    let again = vm
        .from_lua(
            &vm.call(f, vec![vm.context(&context, &quiet).unwrap()])
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(again["a"], out["a"]);
    assert_eq!(again["b"], out["b"]);
    let other = Context { seed: 8, ..context };
    let other = vm
        .from_lua(
            &vm.call(f, vec![vm.context(&other, &quiet).unwrap()])
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    assert_ne!(other["a"], out["a"]);
    let err = vm
        .call(
            &vm.load("z.lua", "local ctx = ... return ctx.rand(0)")
                .unwrap(),
            vec![vm.context(&context, &quiet).unwrap()],
        )
        .unwrap_err();
    assert!(
        matches!(err, Fault::Ran(ref m) if m.contains("at least 1")),
        "{err}"
    );
}

#[test]
fn a_host_call_stops_the_clock_and_the_rest_of_the_call_keeps_its_time() {
    let quick = Limits {
        time: Duration::from_millis(50),
        ..Limits::default()
    };
    let slow = "host() for i = 1, 400000 do end return 'done'";
    let said = |back: Option<mlua::Value>| matches!(back, Some(LuaValue::String(s)) if matches!(s.to_str(), Ok(text) if text == "done"));

    let vm = Vm::new(quick.clone()).unwrap();
    let clock = vm.clock();
    let host = vm
        .lua()
        .create_function(move |_: &mlua::Lua, (): ()| {
            let _stopped = clock.stop();
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        })
        .unwrap();
    vm.global("host", LuaValue::Function(host)).unwrap();
    let chunk = vm.load("slow", slow).unwrap();
    assert!(said(vm.call(&chunk, vec![]).unwrap()));

    // The same call without the stop runs past its time.
    let vm = Vm::new(quick).unwrap();
    let host = vm
        .lua()
        .create_function(move |_: &mlua::Lua, (): ()| {
            std::thread::sleep(Duration::from_millis(200));
            Ok(())
        })
        .unwrap();
    vm.global("host", LuaValue::Function(host)).unwrap();
    let chunk = vm.load("slow", slow).unwrap();
    let err = vm.call(&chunk, vec![]).unwrap_err().to_string();
    assert!(err.contains("past its time limit"), "{err}");
}

#[test]
fn require_reaches_the_functions_own_folder_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("helpers.lua"), "return { one = 1 }").unwrap();
    std::fs::create_dir(dir.path().join("tables")).unwrap();
    std::fs::write(
        dir.path().join("tables").join("split.lua"),
        "return { two = 2 }",
    )
    .unwrap();
    let vm = vm();
    vm.confine_require(dir.path()).unwrap();
    assert_eq!(
        eval(
            &vm,
            "local h = require('helpers') local s = require('tables/split') return h.one + s.two"
        ),
        json!(3)
    );
    for (name, why) in [
        ("../secret", "a library is named like"),
        ("/etc/passwd", "a library is named like"),
        ("", "a library is named like"),
        ("nope", "No such file"),
    ] {
        let err = vm
            .call(
                &vm.load("r.lua", &format!("require({name:?})")).unwrap(),
                vec![],
            )
            .unwrap_err();
        assert!(
            matches!(err, Fault::Ran(ref m) if m.contains(why)),
            "{name}: {err}"
        );
    }
}

#[test]
fn package_require_reads_data_and_functions_and_nothing_outside() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("data")).unwrap();
    std::fs::create_dir(dir.path().join("functions")).unwrap();
    std::fs::write(
        dir.path().join("data").join("words.lua"),
        "return { one = 1 }",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("functions").join("helpers.lua"),
        "return { two = 2 }",
    )
    .unwrap();
    let vm = vm();
    vm.confine_package(dir.path()).unwrap();
    assert_eq!(
        eval(
            &vm,
            "local w = require('data/words') local h = require('helpers') return w.one + h.two"
        ),
        json!(3)
    );
    // Calling it again comes from the cache, and editing the file changes nothing.
    std::fs::write(
        dir.path().join("data").join("words.lua"),
        "return { one = 9 }",
    )
    .unwrap();
    assert_eq!(eval(&vm, "return require('data/words').one"), json!(1));
    for (name, why) in [
        ("data/../secret", "named like"),
        ("../secret", "named like"),
        ("/etc/passwd", "named like"),
        ("", "named like"),
        ("data/nope", "require(\"data/nope\")"),
    ] {
        let err = vm
            .call(
                &vm.load("r.lua", &format!("require({name:?})")).unwrap(),
                vec![],
            )
            .unwrap_err();
        assert!(
            matches!(err, Fault::Ran(ref m) if m.contains(why)),
            "{name}: {err}"
        );
    }
}
