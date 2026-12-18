use super::*;

#[tokio::test]
async fn a_missing_model_offers_a_yes_no_download_and_dispatches_it() {
    let http = reqwest::Client::new();
    let (job_tx, mut job_rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    let mut app = audition_app();
    let dir = std::env::temp_dir().join(format!("bmaud-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let layout = bm_core::Layout {
        engine: "vieneu".into(),
        ..bm_core::Layout::new(&dir)
    };
    layout.ensure().unwrap();
    std::fs::create_dir_all(layout.settings().parent().unwrap()).unwrap();
    std::fs::write(
        layout.settings(),
        serde_json::json!({
            "engine": "vieneu",
            "models_release": "https://presets.example.com"
        })
        .to_string(),
    )
    .unwrap();
    app.layout = layout;

    let seg_key = op_key(&OpRequest {
        op: Op::PreviewVoice,
        ..Default::default()
    });
    app.audition = Some("Adam".into());
    app.inflight.push(seg_key.clone());
    app.apply(Ev::Done(DoneKind::Op {
        op: Op::PreviewVoice,
        key: seg_key,
        ok: false,
        voice: Some("Adam".into()),
        audio_b64: None,
        line_speaker: None,
        line_text: None,
    }));

    assert!(
        app.audition.is_none(),
        "the failed render releases the slot"
    );
    let confirm = match &app.screen {
        Screen::Confirm(c) => c.clone(),
        other => panic!("expected a yes/no download prompt, got {other:?}"),
    };
    assert!(matches!(confirm.action, ConfirmAction::DownloadModels));
    let body = confirm.body.join(" ");
    assert!(body.contains("not installed"), "{body}");
    assert!(body.contains("https://presets.example.com"), "{body}");
    assert!(body.contains("Enter / y"), "{body}");
    assert!(app.status.text.contains("download it?"), "{:?}", app.status);

    // Yes returns to the picker and dispatches the local download job.
    handle_key(&mut app, key(KeyCode::Char('y')), &http, &job_tx).await;
    assert!(
        matches!(app.screen, Screen::Pick(_)),
        "accepting must keep the picker so T works after the download: {:?}",
        app.screen
    );
    match job_rx
        .try_recv()
        .expect("yes dispatches a download job")
        .into_bare()
    {
        Job::DownloadModels { .. } => {}
        other => panic!("expected DownloadModels, got {other:?}"),
    }
    assert!(app.status.text.contains("downloading"), "{:?}", app.status);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_missing_model_without_a_release_says_how_to_configure_one() {
    let mut app = audition_app();
    let dir = std::env::temp_dir().join(format!("bmaud-norelease-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let layout = bm_core::Layout {
        engine: "vieneu".into(),
        ..bm_core::Layout::new(&dir)
    };
    layout.ensure().unwrap();
    app.layout = layout;
    let key = op_key(&OpRequest {
        op: Op::PreviewVoice,
        ..Default::default()
    });
    app.audition = Some("Adam".into());
    app.apply(Ev::Done(DoneKind::Op {
        op: Op::PreviewVoice,
        key: key.clone(),
        ok: false,
        voice: Some("Adam".into()),
        audio_b64: None,
        line_speaker: None,
        line_text: None,
    }));
    assert!(
        matches!(app.screen, Screen::Pick(_)),
        "without a release there is nothing to download from: {:?}",
        app.screen
    );
    assert!(app.status.text.contains(":release"), "{:?}", app.status);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn tasks_filter_accepts_j_and_k_instead_of_moving() {
    let http = reqwest::Client::new();
    let (job_tx, mut job_rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    let mut app = tasks_app();
    app.screen = Screen::Tasks(TasksView::new());
    handle_key(&mut app, key(KeyCode::Char('j')), &http, &job_tx).await;
    match &app.screen {
        Screen::Tasks(v) => {
            assert_eq!(v.filter, "j");
            assert_eq!(v.cursor, 0, "typing resets the cursor, it never moves it");
        }
        other => panic!("typing must filter, got {other:?}"),
    }
    handle_key(&mut app, key(KeyCode::Char('k')), &http, &job_tx).await;
    match &app.screen {
        Screen::Tasks(v) => assert_eq!(v.filter, "jk"),
        other => panic!("typing must filter, got {other:?}"),
    }
    assert!(
        job_rx.try_recv().is_err(),
        "a filter keystroke must not dispatch"
    );
}

#[tokio::test]
async fn a_blocked_model_holds_audition_before_dispatch() {
    let http = reqwest::Client::new();
    let (job_tx, mut job_rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    let mut app = audition_app();
    app.model = Some(bm_proto::ModelStatus::new(
        "pocket",
        bm_proto::ModelState::NeedsLogin,
    ));
    handle_key(&mut app, key(KeyCode::Char('T')), &http, &job_tx).await;
    assert!(
        job_rx.try_recv().is_err(),
        "the preview op must not be dispatched"
    );
    assert!(app.audition.is_none());
    assert!(
        app.status.text.contains("Hugging Face login"),
        "say why: {:?}",
        app.status
    );
}

#[tokio::test]
async fn a_local_missing_model_holds_audition_and_names_release() {
    let http = reqwest::Client::new();
    let (job_tx, mut job_rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
    let mut app = audition_app();
    let dir = std::env::temp_dir().join(format!("bmaud-held-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let layout = bm_core::Layout {
        engine: "vieneu".into(),
        ..bm_core::Layout::new(&dir)
    };
    layout.ensure().unwrap();
    app.layout = layout;
    handle_key(&mut app, key(KeyCode::Char('T')), &http, &job_tx).await;
    assert!(
        job_rx.try_recv().is_err(),
        "a missing local model blocks before dispatch"
    );
    assert!(app.audition.is_none());
    assert!(app.status.text.contains(":release"), "{:?}", app.status);
    let _ = std::fs::remove_dir_all(&dir);
}
