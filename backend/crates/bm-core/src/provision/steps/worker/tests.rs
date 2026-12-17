use super::*;

#[test]
fn the_restart_stop_script_cannot_match_its_own_ssh_shell() {
    let stop = stop_for_restart_script();
    assert!(stop.contains("bm-agent.*worke[r]"), "{stop}");
    assert!(
        !stop.contains("./bm-agent"),
        "no launch command beside kill: {stop}"
    );
    assert!(!stop.contains("worker --serve-tasks"), "{stop}");
    assert!(stop.contains("WORKER-NONE"), "{stop}");
    assert!(stop.contains("WORKER-STOPPED:"), "{stop}");
    assert!(stop.contains("WORKER-NO-PGREP"), "{stop}");
    assert!(stop.contains("command -v pgrep"), "{stop}");
}

#[test]
fn the_restart_scripts_parse_as_posix_shell() {
    for script in [
        stop_for_restart_script(),
        worker_launch_script("192.0.2.5", None),
        worker_launch_script("192.0.2.5", Some(bm_proto::now_secs() + 60)),
    ] {
        let out = std::process::Command::new("sh")
            .args(["-n", "-c", &script])
            .output()
            .expect("sh exists on test machines");
        assert!(
            out.status.success(),
            "shell syntax error: {}\n{script}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn stop_outcome_reads_every_marker() {
    assert_eq!(
        parse_stop_outcome("WORKER-NONE\n").unwrap(),
        StopOutcome::NotRunning
    );
    assert_eq!(
        parse_stop_outcome("WORKER-STOPPED:0\n").unwrap(),
        StopOutcome::Stopped
    );
    assert!(parse_stop_outcome("WORKER-STOPPED:2\n")
        .unwrap_err()
        .to_string()
        .contains("would not stop"));
    assert!(parse_stop_outcome("WORKER-NO-PGREP\n")
        .unwrap_err()
        .to_string()
        .contains("pgrep is missing"));
    assert!(parse_stop_outcome("???\n")
        .unwrap_err()
        .to_string()
        .contains("unexpected worker stop output"));
}

#[test]
fn restart_skips_the_launch_when_no_worker_was_running() {
    let mut scripts = Vec::new();
    let mut replies = vec![(0, "WORKER-NONE\n".to_string(), String::new())].into_iter();
    let out = restart_worker_with(
        |script, secs| {
            scripts.push((script.to_string(), secs));
            Ok(replies.next().unwrap())
        },
        "192.0.2.5",
        None,
    )
    .unwrap();
    assert_eq!(out, None);
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0], (stop_for_restart_script(), 30));
}

#[test]
fn restart_stops_the_old_worker_then_launches_the_new_agent() {
    let mut scripts = Vec::new();
    let mut replies = vec![
        (0, "WORKER-STOPPED:0\n".to_string(), String::new()),
        (0, "STARTED:4242\n".to_string(), String::new()),
    ]
    .into_iter();
    let out = restart_worker_with(
        |script, secs| {
            scripts.push((script.to_string(), secs));
            Ok(replies.next().unwrap())
        },
        "192.0.2.5",
        None,
    )
    .unwrap();
    assert_eq!(out.as_deref(), Some("4242"));
    assert_eq!(scripts.len(), 2);
    assert_eq!(scripts[0], (stop_for_restart_script(), 30));
    assert_eq!(scripts[1], (worker_launch_script("192.0.2.5", None), 60));
}

#[test]
fn restart_reports_failures_and_never_launches_over_a_live_worker() {
    let mut scripts = Vec::new();
    let mut replies = vec![(0, "WORKER-STOPPED:1\n".to_string(), String::new())].into_iter();
    let err = restart_worker_with(
        |script, secs| {
            scripts.push((script.to_string(), secs));
            Ok(replies.next().unwrap())
        },
        "192.0.2.5",
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("would not stop"), "{err}");
    assert_eq!(
        scripts.len(),
        1,
        "must not launch over a worker that is still alive"
    );

    let err = restart_worker_with(
        |_, _| Ok((7, String::new(), "stop failed".into())),
        "192.0.2.5",
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("worker stop exited 7"), "{err}");

    let mut replies = vec![
        (0, "WORKER-STOPPED:0\n".to_string(), String::new()),
        (9, String::new(), "launch failed".to_string()),
    ]
    .into_iter();
    let err =
        restart_worker_with(|_, _| Ok(replies.next().unwrap()), "192.0.2.5", None).unwrap_err();
    assert!(err.to_string().contains("worker launch exited 9"), "{err}");

    let mut replies = vec![
        (0, "WORKER-STOPPED:0\n".to_string(), String::new()),
        (0, "odd output".to_string(), String::new()),
    ]
    .into_iter();
    let err =
        restart_worker_with(|_, _| Ok(replies.next().unwrap()), "192.0.2.5", None).unwrap_err();
    assert!(
        err.to_string().contains("unexpected worker start output"),
        "{err}"
    );
}
