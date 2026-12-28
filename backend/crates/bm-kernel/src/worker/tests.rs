use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use serde_json::json;

use crate::cache::Cache;
use crate::job::{self, Packet, Source};
use crate::keys::sha256;
use crate::ledger::{LogKind, Status};
use crate::protocol::*;
use crate::runner::Outcome;
use crate::steps::StepId;
use crate::testkit::{unit, Rig, POST, SLOW};
use crate::wire::*;

type TlsServerStream = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;

/// Listens on a free port with a fresh TLS 1.3 identity, runs `talk` with the
/// one connection it accepts, and returns `(address, handle)`.
fn conductor<T: Send + 'static>(
    talk: impl FnOnce(&mut TlsServerStream) -> T + Send + 'static,
) -> (String, thread::JoinHandle<T>) {
    let id = crate::tls::Identity::generate().unwrap();
    let cfg = crate::tls::server_config(&id).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!(
        "127.0.0.1:{}#{}",
        listener.local_addr().unwrap().port(),
        id.fingerprint
    );
    let handle = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let conn = rustls::ServerConnection::new(cfg).unwrap();
        let mut stream = rustls::StreamOwned::new(conn, tcp);
        let _ = stream.flush();
        talk(&mut stream)
    });
    (address, handle)
}

fn worker_at(address: &str, name: &str, secret: &str, cache: Cache, runtimes: Vec<String>) -> Worker {
    let (addr, pin) = address.split_once('#').expect("address#pin");
    Worker::new(addr, name, secret, cache, runtimes).pin(pin)
}

fn ready() -> (Rig, Packet, job::AtHand) {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    rig.function("post", POST);
    let (ws, pool) = rig.open();
    let library = rig.root.path().join("library");
    let packet = job::packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let hand = job::AtHand::new(&ws, &library);
    (rig, packet, hand)
}

fn slow() -> (Rig, Packet, job::AtHand) {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    rig.function("slow", SLOW);
    let (ws, pool) = rig.open();
    let library = rig.root.path().join("library");
    let packet = job::packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let hand = job::AtHand::new(&ws, &library);
    (rig, packet, hand)
}

/// Offers `packet` as job 7, syncs what is wanted with `bytes`, reads until
/// the `Done` or the `Error`, drains a `Done`'s blob stream and says bye.
/// Returns the last message and how many beats came before it.
fn run_offer(
    packet: Packet,
    bytes: impl Fn(&Entry) -> Vec<u8> + Send + 'static,
    heartbeat_ms: u64,
) -> (String, thread::JoinHandle<(Message, usize)>) {
    conductor(move |stream| {
        receive(stream).unwrap();
        send(
            stream,
            &Message::Welcome {
                interface: INTERFACE,
                heartbeat_ms,
            },
        )
        .unwrap();
        send(
            stream,
            &Message::Offer {
                job: 7,
                workspace: packet.workspace.clone(),
                unit: packet.unit,
                step: packet.step,
                key: packet.key,
                events: packet.events.clone(),
                route_health: serde_json::Value::Null,
            },
        )
        .unwrap();
        write_need(stream, &packet.entries).unwrap();
        match read_frame(stream).unwrap() {
            Frame::Want(ids) => {
                for entry in packet
                    .entries
                    .iter()
                    .filter(|entry| ids.contains(&entry.id))
                {
                    write_blob(stream, entry).unwrap();
                    stream.write_all(&bytes(entry)).unwrap();
                }
                write_end(stream).unwrap();
            }
            Frame::Message(value) => match serde_json::from_value::<Message>(value).unwrap() {
                Message::Accepted => {}
                other => panic!("expected a want or an accepted, got {other:?}"),
            },
            other => panic!("expected a want or an accepted, got {other:?}"),
        }
        let mut beats = 0;
        let last = loop {
            match read_frame(stream).unwrap() {
                Frame::Message(value) => match serde_json::from_value::<Message>(value).unwrap() {
                    Message::Beat { job: Some(7) } => beats += 1,
                    Message::Beat { .. } => {}
                    done @ Message::Done { .. } => break done,
                    error @ Message::Error { .. } => break error,
                    other => panic!("expected a beat, a done or an error, got {other:?}"),
                },
                other => panic!("expected a message, got {other:?}"),
            }
        };
        if let Message::Done { ref blobs, .. } = last {
            let mut seen = 0;
            loop {
                match read_frame(stream).unwrap() {
                    Frame::End => break,
                    Frame::Blob(entry) => {
                        let mut buf = Vec::new();
                        blob_bytes(stream, &entry).read_to_end(&mut buf).unwrap();
                        assert_eq!(sha256(&buf), entry.hash);
                        seen += 1;
                    }
                    other => panic!("expected a blob or an end, got {other:?}"),
                }
            }
            assert_eq!(seen, blobs.len());
        }
        send(
            stream,
            &Message::Bye {
                why: "over".to_owned(),
            },
        )
        .unwrap();
        (last, beats)
    })
}

#[test]
fn a_join_names_the_worker_its_secret_its_interface_and_its_runtimes() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let (address, fake) = conductor(|stream| {
        let hello = receive(stream).unwrap();
        let mut expected_runtimes = vec!["op".to_owned()];
        for (bin, flag) in [("ffmpeg", "-version"), ("sox", "--version")] {
            if crate::mix::probe_tool(bin, flag) {
                expected_runtimes.push(bin.to_owned());
            }
        }
        assert_eq!(
            hello,
            Message::Hello {
                name: "lan".to_owned(),
                secret: "s3".to_owned(),
                interface: INTERFACE,
                runtimes: expected_runtimes,
                prefer: Vec::new(),
                max_jobs: None,
                version: crate::build_info::VERSION.to_owned(),
                git_sha: crate::build_info::GIT_SHA.to_owned(),
                target: crate::build_info::TARGET.to_owned(),
                release_tag: crate::build_info::RELEASE_TAG.map(str::to_owned),
                capabilities: Vec::new(),
                worker_id: String::new(),
                priority_chain: Vec::new(),
                disabled_steps: Vec::new(),
            }
        );
        send(
            stream,
            &Message::Welcome {
                interface: INTERFACE,
                heartbeat_ms: 10_000,
            },
        )
        .unwrap();
        send(
            stream,
            &Message::Bye {
                why: "over".to_owned(),
            },
        )
        .unwrap();
    });
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    let log = String::from_utf8(log).unwrap();
    assert!(log.contains("joined as lan at "), "{log}");
    fake.join().unwrap();
}

#[test]
fn a_refused_join_ends_the_worker_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let (address, fake) = conductor(|stream| {
        receive(stream).unwrap();
        send(
            stream,
            &Message::Refused {
                why: "wrong join secret".to_owned(),
            },
        )
        .unwrap();
    });
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Refused("wrong join secret".to_owned())
    );
    fake.join().unwrap();
}

#[test]
fn an_offer_is_answered_with_what_the_cache_lacks_and_the_result_comes_back() {
    let (_rig, packet, hand) = ready();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let settings = packet
        .entries
        .iter()
        .find(|entry| entry.id == "settings")
        .unwrap()
        .clone();
    cache
        .put(settings.kind, &hand.blob(&settings).unwrap())
        .unwrap();
    let entries = packet.entries.clone();
    let hand_for_fake = hand.clone();
    let (address, fake) = conductor(move |stream| {
        receive(stream).unwrap();
        send(
            stream,
            &Message::Welcome {
                interface: INTERFACE,
                heartbeat_ms: 10_000,
            },
        )
        .unwrap();
        send(
            stream,
            &Message::Offer {
                job: 7,
                workspace: packet.workspace.clone(),
                unit: packet.unit,
                step: packet.step,
                key: packet.key,
                events: packet.events.clone(),
                route_health: serde_json::Value::Null,
            },
        )
        .unwrap();
        write_need(stream, &entries).unwrap();
        let want = match read_frame(stream).unwrap() {
            Frame::Want(ids) => ids,
            other => panic!("expected a want, got {other:?}"),
        };
        let expected: Vec<String> = entries
            .iter()
            .filter(|entry| entry.id != "settings")
            .map(|entry| entry.id.clone())
            .collect();
        assert_eq!(want, expected);
        for entry in entries.iter().filter(|entry| want.contains(&entry.id)) {
            write_blob(stream, entry).unwrap();
            stream
                .write_all(&hand_for_fake.blob(entry).unwrap())
                .unwrap();
        }
        write_end(stream).unwrap();
        match receive(stream).unwrap() {
            Message::Done { job, done, blobs } => {
                assert_eq!(job, 7);
                assert_eq!(done.outcome, Outcome::Next);
                assert!(
                    done.events.iter().any(|kind| matches!(
                        kind,
                        LogKind::Artifact { record }
                            if record.contract == "SourceText"
                                && record.status == Status::Accepted
                                && record.key == packet.key
                    )),
                    "{:?}",
                    done.events
                );
                let mut seen = 0;
                loop {
                    match read_frame(stream).unwrap() {
                        Frame::End => break,
                        Frame::Blob(entry) => {
                            let mut bytes = Vec::new();
                            blob_bytes(stream, &entry).read_to_end(&mut bytes).unwrap();
                            assert_eq!(sha256(&bytes), entry.hash);
                            seen += 1;
                        }
                        other => panic!("expected a blob or an end, got {other:?}"),
                    }
                }
                assert_eq!(seen, blobs.len());
            }
            other => panic!("expected a done, got {other:?}"),
        }
        send(
            stream,
            &Message::Bye {
                why: "over".to_owned(),
            },
        )
        .unwrap();
    });
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    fake.join().unwrap();
    let log = String::from_utf8(log).unwrap();
    assert!(log.contains("job 7: synced "), "{log}");
    assert!(log.contains("job 7 crawl.clean on chapter "), "{log}");
    assert!(log.trim_end().ends_with(": next"), "{log}");
}

#[test]
fn a_worker_that_holds_everything_answers_accepted_and_runs_the_job() {
    let (_rig, packet, hand) = ready();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    for entry in &packet.entries {
        cache.put(entry.kind, &hand.blob(entry).unwrap()).unwrap();
    }
    let entries = packet.entries.clone();
    let (address, fake) = conductor(move |stream| {
        receive(stream).unwrap();
        send(
            stream,
            &Message::Welcome {
                interface: INTERFACE,
                heartbeat_ms: 10_000,
            },
        )
        .unwrap();
        send(
            stream,
            &Message::Offer {
                job: 7,
                workspace: packet.workspace.clone(),
                unit: packet.unit,
                step: packet.step,
                key: packet.key,
                events: packet.events.clone(),
                route_health: serde_json::Value::Null,
            },
        )
        .unwrap();
        write_need(stream, &entries).unwrap();
        match receive(stream).unwrap() {
            Message::Accepted => {}
            other => panic!("expected an accepted, got {other:?}"),
        }
        match receive(stream).unwrap() {
            Message::Done { job, done, .. } => {
                assert_eq!(job, 7);
                assert_eq!(done.outcome, Outcome::Next);
            }
            other => panic!("expected a done, got {other:?}"),
        }
        loop {
            match read_frame(stream).unwrap() {
                Frame::End => break,
                Frame::Blob(entry) => {
                    let mut bytes = Vec::new();
                    blob_bytes(stream, &entry).read_to_end(&mut bytes).unwrap();
                    assert_eq!(sha256(&bytes), entry.hash);
                }
                other => panic!("expected a blob or an end, got {other:?}"),
            }
        }
        send(
            stream,
            &Message::Bye {
                why: "over".to_owned(),
            },
        )
        .unwrap();
    });
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    fake.join().unwrap();
    let log = String::from_utf8(log).unwrap();
    assert!(log.contains("job 7: nothing to sync"), "{log}");
}

#[test]
fn a_blob_that_arrives_broken_ends_the_connection() {
    let (_rig, packet, _hand) = ready();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let entries = packet.entries.clone();
    let (address, fake) = conductor(move |stream| {
        receive(stream).unwrap();
        send(
            stream,
            &Message::Welcome {
                interface: INTERFACE,
                heartbeat_ms: 10_000,
            },
        )
        .unwrap();
        send(
            stream,
            &Message::Offer {
                job: 7,
                workspace: packet.workspace.clone(),
                unit: packet.unit,
                step: packet.step,
                key: packet.key,
                events: packet.events.clone(),
                route_health: serde_json::Value::Null,
            },
        )
        .unwrap();
        write_need(stream, &entries).unwrap();
        let want = match read_frame(stream).unwrap() {
            Frame::Want(ids) => ids,
            other => panic!("expected a want, got {other:?}"),
        };
        let first = entries
            .iter()
            .find(|entry| entry.id == want[0])
            .unwrap()
            .clone();
        let broken = Entry {
            kind: first.kind,
            id: first.id,
            hash: first.hash,
            size: 3,
        };
        write_blob(stream, &broken).unwrap();
        stream.write_all(b"zzz").unwrap();
        let error = read_frame(stream).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    });
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    match worker.serve(&mut log).unwrap() {
        Ended::Lost(text) => assert!(text.contains("a blob arrived as"), "{text}"),
        other => panic!("expected lost, got {other:?}"),
    }
    fake.join().unwrap();
}

#[test]
fn a_worker_beats_while_a_job_runs() {
    let (_rig, packet, hand) = slow();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let (address, fake) = run_offer(packet, move |entry| hand.blob(entry).unwrap(), 10_000);
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()])
        .heartbeat(Duration::from_millis(20));
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    let (last, beats) = fake.join().unwrap();
    assert!(matches!(last, Message::Done { .. }), "{last:?}");
    assert!(beats >= 1, "no beat before the done: {beats}");
}

#[test]
fn a_job_that_broke_is_an_error_not_a_done() {
    let (_rig, mut packet, hand) = ready();
    let broken: Vec<u8> = b"return {".to_vec();
    let post = packet
        .entries
        .iter_mut()
        .find(|entry| entry.id == "workspace/functions/post.lua")
        .unwrap();
    post.hash = sha256(&broken);
    post.size = broken.len() as u64;
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let hand_for_fake = hand.clone();
    let (address, fake) = run_offer(
        packet,
        move |entry| {
            if entry.id == "workspace/functions/post.lua" {
                broken.clone()
            } else {
                hand_for_fake.blob(entry).unwrap()
            }
        },
        10_000,
    );
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    let (last, _) = fake.join().unwrap();
    match last {
        Message::Error { job, why } => {
            assert_eq!(job, 7);
            assert!(!why.is_empty());
        }
        other => panic!("expected an error, got {other:?}"),
    }
    let log = String::from_utf8(log).unwrap();
    assert!(log.contains("job 7 broke: "), "{log}");
}

#[test]
fn the_cache_is_evicted_to_what_the_settings_name() {
    let rig = Rig::new();
    rig.setting("storage.worker_cache_gb", json!(0));
    let id = rig.chapter("https://x/1", "One", "text");
    rig.function("post", POST);
    let (ws, pool) = rig.open();
    let library = rig.root.path().join("library");
    let packet = job::packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let hand = job::AtHand::new(&ws, &library);
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let (address, fake) = run_offer(packet, move |entry| hand.blob(entry).unwrap(), 10_000);
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    fake.join().unwrap();
    assert_eq!(worker.cache.used().unwrap(), 0);

    let (_rig, packet, hand) = ready();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let (address, fake) = run_offer(packet, move |entry| hand.blob(entry).unwrap(), 10_000);
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()]);
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    fake.join().unwrap();
    assert!(worker.cache.used().unwrap() > 0);
}

#[test]
fn a_heartbeat_the_conductor_asks_for_wins_when_it_is_shorter() {
    let (_rig, packet, hand) = slow();
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), u64::MAX);
    let (address, fake) = run_offer(packet, move |entry| hand.blob(entry).unwrap(), 20);
    let mut log = Vec::new();
    let worker = worker_at(&address, "lan", "s3", cache, vec!["op".to_owned()])
        .heartbeat(Duration::from_secs(10));
    assert_eq!(
        worker.serve(&mut log).unwrap(),
        Ended::Bye("over".to_owned())
    );
    let (last, beats) = fake.join().unwrap();
    assert!(matches!(last, Message::Done { .. }), "{last:?}");
    assert!(beats >= 1, "no beat before the done: {beats}");
}
