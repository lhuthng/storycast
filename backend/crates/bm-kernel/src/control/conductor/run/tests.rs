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
