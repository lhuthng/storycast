use super::*;
use serde_json::json;

#[test]
fn a_note_is_one_json_line_with_the_time_the_box_and_the_event() {
    let dir = tempfile::tempdir().unwrap();
    let boxes = Boxes::open(dir.path());
    boxes
        .note(
            "lan",
            "hello",
            json!({ "runtimes": ["op"], "interface": 1 }),
        )
        .unwrap();
    boxes.note("lan", "bye", json!({})).unwrap();
    let text = fs::read_to_string(dir.path().join("boxes.jsonl")).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    let first: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first["box"], json!("lan"));
    assert_eq!(first["event"], json!("hello"));
    assert!(first["time"].as_u64().unwrap() > 0);
    assert_eq!(first["runtimes"], json!(["op"]));
}

#[test]
fn the_log_sits_beside_the_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("box");
    let boxes = Boxes::open(&root);
    boxes.note("lan", "hello", json!({})).unwrap();
    assert!(root.join("boxes.jsonl").is_file());
}
