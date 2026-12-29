use super::*;

#[test]
fn reopening_a_tracked_job_resets_its_tries_and_rate_waits() {
    let mut track = Track {
        tries: 4,
        rate_waits: 3,
        done: true,
        excluded: true,
        not_before: Some(Instant::now()),
        ..Track::default()
    };
    reopen_track(&mut track);
    assert_eq!(track.tries, 0);
    assert_eq!(track.rate_waits, 0);
    assert!(!track.done);
    assert!(!track.excluded);
    assert!(track.not_before.is_none());
}
