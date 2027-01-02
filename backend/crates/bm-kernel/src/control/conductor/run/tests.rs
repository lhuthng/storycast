use super::*;

#[test]
fn shorten_failure_reason_truncates_on_char_boundaries() {
    let long = format!("{}tail", "é".repeat(100));
    let short = shorten_failure_reason("failed", &long);
    assert_eq!(short.chars().count(), 81);
    assert!(short.ends_with('…'));
    let ascii = "a".repeat(100);
    assert_eq!(shorten_failure_reason("failed", &ascii).chars().count(), 81);
    assert_eq!(shorten_failure_reason("rate_limited", "Retry in 30 seconds."), "Rate limited (Retry in 30 seconds)");
}

#[tokio::test]
async fn resume_clears_pause_when_run_is_already_active() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("ws");
    Workspace::create_at(&ws_dir, "ws", &json!({})).unwrap();
    let server = ConductorServer::new(
        ws_dir,
        StorePaths::new(dir.path()),
        "join-secret-unpause".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let state = handle.state.clone();
    state.run_active.store(true, Ordering::SeqCst);
    state.run_pause.store(true, Ordering::SeqCst);
    set_run_state_inner(&state, "paused");

    let res = resume_run_inner(state.clone(), false, None);
    assert_eq!(res.0["state"], "running");
    assert!(!state.run_pause.load(Ordering::SeqCst));
    assert_eq!(state.run_state.read().unwrap().as_str(), "running");

    state.run_active.store(false, Ordering::SeqCst);
    handle.shutdown();
}
