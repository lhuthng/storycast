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
        route_health: serde_json::Value::Null,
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
            version: "0.2.4".to_owned(),
            git_sha: "407c274".to_owned(),
            target: "linux-x86_64".to_owned(),
            release_tag: Some("dev-407c274".to_owned()),
            capabilities: vec!["tts:chatterbox".to_owned()],
            worker_id: "w_0123456789abcdef".to_owned(),
            priority_chain: vec!["render.speak".to_owned(), "merge.mix".to_owned()],
            disabled_steps: Vec::new(),
        },
        Message::Update {
            tag: "v0.2.5".to_owned(),
            repo: "lhuthng/storycast".to_owned(),
            why: "interface 1 is wanted".to_owned(),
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
            route_health: serde_json::Value::Null,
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
        Message::Cancel {
            job: 7,
            why: "cast changed".to_owned(),
        },
        Message::Cancelled { job: 7 },
        Message::RecheckCapabilities,
        Message::Capabilities {
            runtimes: vec!["op".to_owned(), "ffmpeg".to_owned()],
            capabilities: vec!["tts:chatterbox".to_owned()],
        },
        Message::SetWorkerPolicy {
            alias: Some("thang".to_owned()),
            priority_chain: Some(vec!["render.speak".to_owned()]),
            disabled_steps: Some(Vec::new()),
            max_jobs: Some(2),
            auto_off: Some(bm_protocol::AutoOffPolicy::default()),
        },
        Message::InstallEngine {
            engine: "chatterbox".to_owned(),
            release_tag: Some("v0.2.4".to_owned()),
            needs_bm_tts: true,
            source: Some(crate::engine::WeightSource {
                kind: crate::engine::SourceKind::HuggingFace,
                repo: Some("ResembleAI/chatterbox".to_owned()),
                revision: Some("main".to_owned()),
                url: None,
                path: None,
                files: vec![crate::engine::WeightFile {
                    name: "tokenizer.json".to_owned(),
                    remote: Some("tokenizer.json".to_owned()),
                    bytes: Some(42),
                    sha256: Some("abc".to_owned()),
                }],
            }),
        },
        Message::EngineInstallResult {
            engine: "chatterbox".to_owned(),
            ok: true,
            message: Some("installed".to_owned()),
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
fn an_old_hello_without_the_new_fields_still_reads() {
    let value = serde_json::json!({
        "type": "hello",
        "name": "old",
        "secret": "s3",
        "interface": INTERFACE,
        "runtimes": ["op"],
    });
    let hello: Message = serde_json::from_value(value).unwrap();
    match hello {
        Message::Hello {
            version,
            git_sha,
            target,
            release_tag,
            capabilities,
            ..
        } => {
            assert!(version.is_empty());
            assert!(git_sha.is_empty());
            assert!(target.is_empty());
            assert_eq!(release_tag, None);
            assert!(capabilities.is_empty());
        }
        other => panic!("expected a hello, got {other:?}"),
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
