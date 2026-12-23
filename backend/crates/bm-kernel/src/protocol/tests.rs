use super::*;
use crate::ids::ChapterId;
use crate::job::{self, Packet};
use crate::keys::sha256;
use crate::store::BlobKind;
use std::io::Cursor;

#[test]
fn a_message_round_trips_through_a_frame() {
    let packet = Packet {
        workspace: "mybook".to_owned(),
        unit: Unit::Chapter {
            id: ChapterId::from_url("https://x/1"),
        },
        step: StepId::CrawlClean,
        key: "00".repeat(32).parse().unwrap(),
        events: Vec::new(),
        entries: Vec::new(),
    };
    let done = job::broke(&packet, "disk full");
    let messages = vec![
        Message::Hello {
            name: "lan".to_owned(),
            secret: "s3".to_owned(),
            interface: INTERFACE,
            runtimes: vec!["op".to_owned()],
            prefer: Vec::new(),
            max_jobs: None,
        },
        Message::Welcome {
            interface: INTERFACE,
            heartbeat_ms: 10_000,
        },
        Message::Refused {
            why: "no".to_owned(),
        },
        Message::Offer {
            job: 7,
            workspace: "mybook".to_owned(),
            unit: packet.unit,
            step: packet.step,
            key: packet.key,
            events: done.events.clone(),
        },
        Message::Accepted,
        Message::Beat { job: Some(7) },
        Message::Done {
            job: 7,
            done: done.clone(),
            blobs: vec![Entry {
                kind: BlobKind::Text,
                id: "some-blob".to_owned(),
                hash: sha256(b"hello"),
                size: 5,
            }],
        },
        Message::Error {
            job: 7,
            why: "broke".to_owned(),
        },
        Message::Bye {
            why: "over".to_owned(),
        },
        Message::Stop {
            workspace: "mybook".to_owned(),
            secret: "s3".to_owned(),
        },
        Message::Stopped {
            workspace: "mybook".to_owned(),
        },
    ];
    for message in messages {
        let mut bytes = Vec::new();
        send(&mut bytes, &message).unwrap();
        let mut cursor = Cursor::new(bytes);
        assert_eq!(receive(&mut cursor).unwrap(), message);
    }
}

#[test]
fn a_json_message_names_its_type() {
    assert_eq!(
        serde_json::to_value(Message::Bye {
            why: "over".to_owned()
        })
        .unwrap(),
        serde_json::json!({"type": "bye", "why": "over"})
    );
}

#[test]
fn anything_but_a_message_is_named() {
    let mut bytes = Vec::new();
    crate::wire::write_need(&mut bytes, &[]).unwrap();
    let error = receive(&mut Cursor::new(bytes)).unwrap_err().to_string();
    assert!(
        error.starts_with("expected a message on the worker wire, got Need"),
        "{error}"
    );
}

#[test]
fn a_secret_is_64_hex_digits_and_two_are_different() {
    let one = new_secret();
    let two = new_secret();
    assert_eq!(one.len(), 64);
    assert_eq!(two.len(), 64);
    assert!(one.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(two.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(one, two);
}

#[test]
fn secrets_match_only_when_equal() {
    assert!(secret_matches("ab", "ab"));
    assert!(!secret_matches("ab", "ac"));
    assert!(!secret_matches("ab", "abc"));
    assert!(!secret_matches("", "a"));
}
