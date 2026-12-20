use super::*;

fn workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    Workspace::create(root.path(), "mybook").unwrap();
    root
}

fn opened(root: &Path) -> Workspace {
    Workspace::open(root, "mybook").unwrap()
}

fn set(path: &str, value: Value) -> Op {
    Op::Edit {
        workspace: "mybook".to_owned(),
        target: Target::Settings,
        action: "set".to_owned(),
        payload: serde_json::json!({ "path": path, "value": value }),
    }
}

fn read(query: &str, args: Value) -> Op {
    Op::Read {
        workspace: "mybook".to_owned(),
        query: query.to_owned(),
        args,
    }
}

fn run(root: &Path, op: &Op) -> OpResult {
    apply(root, op, false).unwrap()
}

#[test]
fn settings_set_writes_one_event_and_setting_it_again_writes_none() {
    let root = workspace();
    let before = opened(root.path()).ledger().events().len();
    let result = run(
        root.path(),
        &set("language.target", serde_json::json!("vi-VN")),
    );
    assert_eq!(result.class, OpClass::Edit);
    assert!(!result.dry_run);
    assert_eq!(result.summary, "set language.target");
    assert!(result.stale.is_empty());
    assert_eq!(result.output["changed"], serde_json::json!(true));
    let ws = opened(root.path());
    assert_eq!(ws.ledger().events().len(), before + 1);
    assert!(matches!(
        &ws.ledger().events()[before].kind,
        LogKind::Op {
            class: OpClass::Edit,
            op: Op::Edit {
                target: Target::Settings,
                action,
                ..
            },
            ..
        } if action == "set"
    ));
    drop(ws);

    let result = run(
        root.path(),
        &set("language.target", serde_json::json!("vi-VN")),
    );
    assert_eq!(result.output["changed"], serde_json::json!(false));
    let ws = opened(root.path());
    assert_eq!(ws.ledger().events().len(), before + 1);
    assert_eq!(
        ws.settings().get("language.target"),
        Some(&serde_json::json!("vi-VN"))
    );
}

#[test]
fn a_dry_run_writes_nothing() {
    let root = workspace();
    let before = opened(root.path()).ledger().events().len();
    let result = apply(
        root.path(),
        &set("language.target", serde_json::json!("vi-VN")),
        true,
    )
    .unwrap();
    assert!(result.dry_run);
    assert_eq!(result.output["changed"], serde_json::json!(true));
    assert_eq!(result.summary, "set language.target");
    let ws = opened(root.path());
    assert_eq!(ws.ledger().events().len(), before);
    assert_eq!(
        ws.settings().get("language.target"),
        Some(&serde_json::json!(""))
    );
}

#[test]
fn status_reports_the_book_and_its_artifacts() {
    let root = workspace();
    let result = run(root.path(), &read("status", serde_json::json!({})));
    assert_eq!(result.class, OpClass::Read);
    assert_eq!(result.output["name"], serde_json::json!("mybook"));
    assert_eq!(result.output["title"], serde_json::json!("mybook"));
    assert_eq!(result.output["chapters"], serde_json::json!(0));
    let contracts: Vec<&str> = result.output["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["contract"].as_str().unwrap())
        .collect();
    assert_eq!(contracts, ["Book", "Cast"]);
    assert_eq!(
        result.output["artifacts"][0]["version"],
        serde_json::json!([1, 0])
    );
    assert_eq!(
        result.output["artifacts"][0]["key"].as_str().unwrap().len(),
        64
    );
    let ws = opened(root.path());
    assert_eq!(ws.ledger().events().len(), 3);
}

#[test]
fn settings_are_read_whole_or_by_path() {
    let root = workspace();
    let whole = run(root.path(), &read("settings", serde_json::json!({}))).output;
    assert_eq!(whole["digest"]["progress_chapters"], serde_json::json!(10));
    let one = run(
        root.path(),
        &read(
            "settings",
            serde_json::json!({ "path": "digest.progress_chapters" }),
        ),
    )
    .output;
    assert_eq!(one, serde_json::json!(10));
    let err = apply(
        root.path(),
        &read("settings", serde_json::json!({ "path": "no.such.setting" })),
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("no setting at no.such.setting"), "{err}");
    let book = run(root.path(), &read("book", serde_json::json!({})));
    assert_eq!(book.output["title"], serde_json::json!("mybook"));
    let cast = run(root.path(), &read("cast", serde_json::json!({})));
    assert_eq!(cast.output["version"], serde_json::json!(0));
}

#[test]
fn what_is_not_built_yet_says_so() {
    let root = workspace();
    let not_built = |op| {
        let err = apply(root.path(), &op, false).unwrap_err().to_string();
        assert!(err.contains("not built yet"), "{err}");
    };
    not_built(Op::Redo {
        workspace: "mybook".to_owned(),
        from: StepId::DigestBible,
        units: vec![Unit::Book],
    });
    let err = apply(
        root.path(),
        &Op::Run {
            workspace: "mybook".to_owned(),
            first: None,
            last: None,
            until: StepId::MergeMix,
            mode: Mode::Go,
        },
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("through the inductor"), "{err}");
    not_built(Op::Stop {
        workspace: "mybook".to_owned(),
    });
    not_built(Op::Edit {
        workspace: "mybook".to_owned(),
        target: Target::Cast,
        action: "set".to_owned(),
        payload: serde_json::json!({}),
    });
    not_built(Op::Edit {
        workspace: "mybook".to_owned(),
        target: Target::Settings,
        action: "delete".to_owned(),
        payload: serde_json::json!({}),
    });
    let err = apply(root.path(), &read("nothing", serde_json::json!({})), false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown read"), "{err}");
    let err = apply(root.path(), &read("show", serde_json::json!({})), false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("show needs args.chapter"), "{err}");
    let err = apply(
        root.path(),
        &read(
            "show",
            serde_json::json!({ "chapter": "1", "contract": "SourceText" }),
        ),
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("no chapter \"1\""), "{err}");
    let err = apply(
        root.path(),
        &Op::Edit {
            workspace: "mybook".to_owned(),
            target: Target::Settings,
            action: "set".to_owned(),
            payload: serde_json::json!({ "path": "x" }),
        },
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("payload.value"), "{err}");
}

#[test]
fn an_op_names_its_workspace_and_prints_as_one_shape() {
    let op = read("status", serde_json::json!({}));
    assert_eq!(op.workspace(), "mybook");
    assert_eq!(
        serde_json::to_value(&op).unwrap(),
        serde_json::json!({ "op": "read", "workspace": "mybook", "query": "status", "args": {} })
    );
    assert_eq!(
        serde_json::to_value(Op::Stop {
            workspace: "mybook".to_owned()
        })
        .unwrap(),
        serde_json::json!({ "op": "stop", "workspace": "mybook" })
    );
    let back: Op = serde_json::from_value(serde_json::json!({
        "op": "edit", "workspace": "mybook", "target": "settings",
        "action": "set", "payload": { "path": "x", "value": 1 }
    }))
    .unwrap();
    assert_eq!(
        back,
        Op::Edit {
            workspace: "mybook".to_owned(),
            target: Target::Settings,
            action: "set".to_owned(),
            payload: serde_json::json!({ "path": "x", "value": 1 }),
        }
    );
    let err = apply(
        root_of_nothing().path(),
        &Op::Read {
            workspace: "nothing".to_owned(),
            query: "status".to_owned(),
            args: serde_json::json!({}),
        },
        false,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("no workspace at"), "{err}");
}

fn root_of_nothing() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}
