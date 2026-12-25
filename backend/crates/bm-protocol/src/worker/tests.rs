use super::*;
use serde_json::json;

#[test]
fn rank_and_missing_step() {
    let chain = PriorityChain::from_steps(&["render.speak", "render.mix"]);
    assert_eq!(chain.rank("render.speak"), 0);
    assert_eq!(chain.rank("render.mix"), 1);
    assert_eq!(chain.rank("unknown"), usize::MAX);
}

#[test]
fn allowed_and_disabled_semantics() {
    let mut chain = PriorityChain::from_steps(&["a", "b"]);
    assert!(chain.is_allowed("a"));
    assert!(chain.is_allowed("unlisted"));
    assert!(!chain.is_disabled("a"));

    chain.set_disabled("a", true);
    assert!(!chain.is_allowed("a"));
    assert!(chain.is_disabled("a"));

    chain.set_disabled("a", false);
    assert!(chain.is_allowed("a"));
    assert!(!chain.is_disabled("a"));

    chain.set_disabled("unlisted", true);
    assert!(!chain.is_allowed("unlisted"));
    assert!(chain.is_disabled("unlisted"));
}

#[test]
fn availability_preserves_disabled() {
    let mut chain = PriorityChain::from_steps(&["a", "b"]);

    chain.set_availability("a", Some("no gpu".to_owned()));
    assert_eq!(
        chain.entries[0].state,
        TaskState::Unavailable {
            reason: "no gpu".to_owned()
        }
    );
    assert!(!chain.is_allowed("a"));

    chain.set_availability("a", None);
    assert_eq!(chain.entries[0].state, TaskState::Active);
    assert!(chain.is_allowed("a"));

    chain.set_disabled("a", true);
    chain.set_availability("a", Some("no gpu".to_owned()));
    assert_eq!(chain.entries[0].state, TaskState::Disabled);
    chain.set_availability("a", None);
    assert_eq!(chain.entries[0].state, TaskState::Disabled);
}

#[test]
fn reorder_moves_listed_first_and_keeps_rest_relative() {
    let mut chain = PriorityChain::from_steps(&["a", "b", "c", "d"]);
    chain.reorder(&["c".to_owned(), "a".to_owned(), "missing".to_owned()]);
    let steps: Vec<&str> = chain.entries.iter().map(|e| e.step.as_str()).collect();
    assert_eq!(steps, vec!["c", "a", "b", "d"]);
}

#[test]
fn task_state_serde_is_internally_tagged() {
    assert_eq!(
        serde_json::to_value(TaskState::Disabled).unwrap(),
        json!({ "state": "disabled" })
    );
    assert_eq!(
        serde_json::to_value(TaskState::Unavailable {
            reason: "busy".to_owned()
        })
        .unwrap(),
        json!({ "state": "unavailable", "reason": "busy" })
    );
    let back: TaskState = serde_json::from_value(json!({ "state": "active" })).unwrap();
    assert_eq!(back, TaskState::Active);
}

#[test]
fn auto_off_policy_defaults_and_round_trip() {
    let policy = AutoOffPolicy::default();
    assert_eq!(policy.mode, AutoOffMode::Never);
    assert_eq!(policy.grace_secs, 600);

    let text = serde_json::to_string(&policy).unwrap();
    assert_eq!(text, r#"{"mode":"never","grace_secs":600}"#);
    assert_eq!(serde_json::from_str::<AutoOffPolicy>(&text).unwrap(), policy);

    let partial: AutoOffPolicy = serde_json::from_str(r#"{"mode":"exit"}"#).unwrap();
    assert_eq!(partial.mode, AutoOffMode::Exit);
    assert_eq!(partial.grace_secs, 600);

    let standby: AutoOffPolicy =
        serde_json::from_str(r#"{"mode":"standby","grace_secs":30}"#).unwrap();
    assert_eq!(standby.mode, AutoOffMode::Standby);
    assert_eq!(standby.grace_secs, 30);
}
