use super::*;
use crate::keys::sha256;
use std::io::Cursor;

#[test]
fn a_need_list_round_trips() {
    let entries = vec![
        Entry {
            kind: BlobKind::Text,
            id: "settings".to_owned(),
            hash: sha256(b"settings"),
            size: 12,
        },
        Entry {
            kind: BlobKind::Bundle,
            id: "core/functions/tidy.lua".to_owned(),
            hash: sha256(b"tidy"),
            size: 0,
        },
    ];
    let mut written = Vec::new();
    write_need(&mut written, &entries).unwrap();
    let mut expected = vec![NEED, 2, 0, 0, 0];
    for entry in &entries {
        expected.push(entry.kind as u8);
        expected.push(entry.id.len() as u8);
        expected.extend_from_slice(entry.id.as_bytes());
        expected.extend_from_slice(entry.hash.as_bytes());
        expected.extend_from_slice(&entry.size.to_le_bytes());
    }
    assert_eq!(written, expected);
    let mut cursor = Cursor::new(written);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Need(entries));
}

#[test]
fn a_want_list_round_trips() {
    let ids = ["a", "b"];
    let mut written = Vec::new();
    write_want(&mut written, &ids).unwrap();
    assert_eq!(written, vec![WANT, 2, 0, 0, 0, 1, b'a', 1, b'b']);
    let mut cursor = Cursor::new(written);
    assert_eq!(
        read_frame(&mut cursor).unwrap(),
        Frame::Want(vec!["a".to_owned(), "b".to_owned()])
    );
}

#[test]
fn a_blob_header_leaves_its_bytes_to_the_reader() {
    let entry = Entry {
        kind: BlobKind::Text,
        id: "abc".to_owned(),
        hash: sha256(b"abc"),
        size: 3,
    };
    let mut written = Vec::new();
    write_blob(&mut written, &entry).unwrap();
    written.extend_from_slice(b"abc");
    write_end(&mut written).unwrap();
    let mut cursor = Cursor::new(written);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Blob(entry.clone()));
    let mut bytes = Vec::new();
    blob_bytes(&mut cursor, &entry)
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"abc");
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::End);
}

#[test]
fn a_message_round_trips() {
    let value = serde_json::json!({"hello": {"name": "lan"}});
    let mut written = Vec::new();
    write_message(&mut written, &value).unwrap();
    let mut cursor = Cursor::new(written);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Message(value));
}

#[test]
fn frames_share_one_stream_in_order() {
    let need = vec![Entry {
        kind: BlobKind::Text,
        id: "settings".to_owned(),
        hash: sha256(b"settings"),
        size: 5,
    }];
    let want = ["a", "b"];
    let entry = Entry {
        kind: BlobKind::Audio,
        id: "clip".to_owned(),
        hash: sha256(b"xyz"),
        size: 3,
    };
    let message = serde_json::json!({"ok": true});
    let mut stream = Vec::new();
    write_need(&mut stream, &need).unwrap();
    write_want(&mut stream, &want).unwrap();
    write_blob(&mut stream, &entry).unwrap();
    stream.extend_from_slice(b"xyz");
    write_end(&mut stream).unwrap();
    write_message(&mut stream, &message).unwrap();

    let mut cursor = Cursor::new(stream);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Need(need));
    assert_eq!(
        read_frame(&mut cursor).unwrap(),
        Frame::Want(vec!["a".to_owned(), "b".to_owned()])
    );
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Blob(entry.clone()));
    let mut bytes = Vec::new();
    blob_bytes(&mut cursor, &entry)
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"xyz");
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::End);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Message(message));
}

#[test]
fn blob_bytes_stop_at_the_blob_and_the_stream_goes_on() {
    let entry = Entry {
        kind: BlobKind::Text,
        id: "abc".to_owned(),
        hash: sha256(b"abc"),
        size: 3,
    };
    let mut wire = Vec::new();
    write_blob(&mut wire, &entry).unwrap();
    wire.extend_from_slice(b"abc");
    write_end(&mut wire).unwrap();
    let mut cursor = Cursor::new(wire);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Blob(entry.clone()));
    let mut bytes = Vec::new();
    blob_bytes(&mut cursor, &entry)
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"abc");
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::End);
    let mut left = Vec::new();
    cursor.read_to_end(&mut left).unwrap();
    assert!(left.is_empty());

    let mut stream = Cursor::new(b"abcxy".to_vec());
    let mut head = Vec::new();
    blob_bytes(&mut stream, &entry)
        .read_to_end(&mut head)
        .unwrap();
    assert_eq!(head, b"abc");
    let mut rest = Vec::new();
    stream.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"xy");
}

#[test]
fn a_closed_stream_is_an_unexpected_eof() {
    let mut empty = Cursor::new([] as [u8; 0]);
    assert_eq!(
        read_frame(&mut empty).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    let mut need = Cursor::new([NEED]);
    assert_eq!(
        read_frame(&mut need).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    let mut blob = Cursor::new([BLOB, 1]);
    assert_eq!(
        read_frame(&mut blob).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn an_unknown_tag_is_invalid_data() {
    let mut cursor = Cursor::new([9u8]);
    let err = read_frame(&mut cursor).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(err.to_string(), "the wire's frame tag is 0 to 4, not 9");
}

#[test]
fn an_unknown_kind_is_invalid_data() {
    let mut cursor = Cursor::new([NEED, 1, 0, 0, 0, 7]);
    let err = read_frame(&mut cursor).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(err.to_string(), "the wire's kind byte is 1 to 4, not 7");
}

#[test]
fn a_list_over_a_million_entries_is_refused() {
    let mut bytes = vec![NEED];
    bytes.extend_from_slice(&2_000_000u32.to_le_bytes());
    let mut cursor = Cursor::new(bytes);
    let err = read_frame(&mut cursor).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        err.to_string(),
        "a list holds at most 1000000 entries, not 2000000"
    );
}

#[test]
fn an_id_over_255_bytes_is_refused() {
    let entry = Entry {
        kind: BlobKind::Text,
        id: "x".repeat(256),
        hash: sha256(b"x"),
        size: 0,
    };
    let mut buffer = Vec::new();
    let err = write_need(&mut buffer, std::slice::from_ref(&entry)).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        err.to_string(),
        "a blob id holds at most 255 bytes, not 256"
    );
    let mut buffer = Vec::new();
    let err = write_blob(&mut buffer, &entry).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        err.to_string(),
        "a blob id holds at most 255 bytes, not 256"
    );
}

#[test]
fn a_message_that_is_not_json_is_invalid_data() {
    let body = b"not json";
    let mut bytes = vec![MESSAGE];
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(body);
    let mut cursor = Cursor::new(bytes);
    let err = read_frame(&mut cursor).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(
        err.to_string().starts_with("a wire message is JSON: "),
        "{err}"
    );
}

#[test]
fn a_large_blob_streams_byte_for_byte() {
    let size = 3 * 1024 * 1024;
    let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let entry = Entry {
        kind: BlobKind::Model,
        id: "large".to_owned(),
        hash: sha256(&data),
        size: size as u64,
    };
    let mut stream = Vec::new();
    write_blob(&mut stream, &entry).unwrap();
    stream.extend_from_slice(&data);
    write_end(&mut stream).unwrap();
    let mut cursor = Cursor::new(stream);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::Blob(entry.clone()));
    let mut back = Vec::new();
    blob_bytes(&mut cursor, &entry)
        .read_to_end(&mut back)
        .unwrap();
    assert_eq!(back, data);
    assert_eq!(read_frame(&mut cursor).unwrap(), Frame::End);
}
