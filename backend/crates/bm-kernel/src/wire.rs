//! The worker wire: one byte framing for the need list, the want list, a blob
//! stream and its end (spec §13).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};

use crate::keys::Hash32;
use crate::store::BlobKind;

/// Frame tags. A blob stream ends with the `END` byte.
pub const END: u8 = 0;
pub const NEED: u8 = 1;
pub const WANT: u8 = 2;
pub const BLOB: u8 = 3;
pub const MESSAGE: u8 = 4;

/// The most entries a need or a want list holds.
const MAX_ENTRIES: u32 = 1_000_000;
/// The most bytes a message holds.
const MAX_MESSAGE: u32 = 64 * 1024 * 1024;

/// One blob on the wire: its kind, its id, its hash and its size in bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: BlobKind,
    pub id: String,
    pub hash: Hash32,
    pub size: u64,
}

/// One frame as it is read. A `Blob` is its header only: the next `size`
/// bytes of the stream are the blob's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Need(Vec<Entry>),
    Want(Vec<String>),
    Blob(Entry),
    End,
    Message(Value),
}

/// Reads the next frame. A stream that ends mid-frame is `UnexpectedEof`;
/// a byte the wire does not allow is `InvalidData`.
pub fn read_frame(from: &mut impl Read) -> io::Result<Frame> {
    let mut tag = [0u8; 1];
    from.read_exact(&mut tag)?;
    match tag[0] {
        END => Ok(Frame::End),
        NEED => {
            let count = read_count(from)?;
            let mut entries = Vec::new();
            for _ in 0..count {
                let kind = kind_from_byte(read_u8(from)?)?;
                let id = read_id(from)?;
                let hash = read_hash(from)?;
                let size = read_u64(from)?;
                entries.push(Entry {
                    kind,
                    id,
                    hash,
                    size,
                });
            }
            Ok(Frame::Need(entries))
        }
        WANT => {
            let count = read_count(from)?;
            let mut ids = Vec::new();
            for _ in 0..count {
                ids.push(read_id(from)?);
            }
            Ok(Frame::Want(ids))
        }
        BLOB => {
            let kind = kind_from_byte(read_u8(from)?)?;
            let id = read_id(from)?;
            let hash = read_hash(from)?;
            let size = read_u64(from)?;
            Ok(Frame::Blob(Entry {
                kind,
                id,
                hash,
                size,
            }))
        }
        MESSAGE => {
            let len = read_u32(from)?;
            if len > MAX_MESSAGE {
                return Err(invalid(format!(
                    "a wire message holds at most {MAX_MESSAGE} bytes, not {len}"
                )));
            }
            let mut bytes = vec![0u8; len as usize];
            from.read_exact(&mut bytes)?;
            let value = serde_json::from_slice(&bytes)
                .map_err(|e| invalid(format!("a wire message is JSON: {e}")))?;
            Ok(Frame::Message(value))
        }
        other => Err(invalid(format!(
            "the wire's frame tag is 0 to 4, not {other}"
        ))),
    }
}

/// The blob's bytes: exactly `entry.size` of them, then the stream goes on.
pub fn blob_bytes<'a, R: Read>(from: &'a mut R, entry: &Entry) -> io::Take<&'a mut R> {
    from.take(entry.size)
}

pub fn write_need(to: &mut impl Write, entries: &[Entry]) -> io::Result<()> {
    write_count(to, NEED, entries.len())?;
    for entry in entries {
        to.write_all(&[entry.kind as u8])?;
        write_id(to, &entry.id)?;
        to.write_all(entry.hash.as_bytes())?;
        to.write_all(&entry.size.to_le_bytes())?;
    }
    Ok(())
}

pub fn write_want(to: &mut impl Write, ids: &[impl AsRef<str>]) -> io::Result<()> {
    write_count(to, WANT, ids.len())?;
    for id in ids {
        write_id(to, id.as_ref())?;
    }
    Ok(())
}

/// Writes a blob's header; the caller then writes exactly `entry.size` bytes.
pub fn write_blob(to: &mut impl Write, entry: &Entry) -> io::Result<()> {
    to.write_all(&[BLOB, entry.kind as u8])?;
    write_id(to, &entry.id)?;
    to.write_all(entry.hash.as_bytes())?;
    to.write_all(&entry.size.to_le_bytes())
}

pub fn write_end(to: &mut impl Write) -> io::Result<()> {
    to.write_all(&[END])
}

pub fn write_message(to: &mut impl Write, value: &Value) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| invalid(format!("a wire message is JSON: {e}")))?;
    let len = bytes.len();
    if len > MAX_MESSAGE as usize {
        return Err(invalid(format!(
            "a wire message holds at most {MAX_MESSAGE} bytes, not {len}"
        )));
    }
    to.write_all(&[MESSAGE])?;
    to.write_all(&(len as u32).to_le_bytes())?;
    to.write_all(&bytes)
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn kind_from_byte(byte: u8) -> io::Result<BlobKind> {
    match byte {
        1 => Ok(BlobKind::Text),
        2 => Ok(BlobKind::Audio),
        3 => Ok(BlobKind::Model),
        4 => Ok(BlobKind::Bundle),
        5 => Ok(BlobKind::Score),
        _ => Err(invalid(format!(
            "the wire's kind byte is 1 to 5, not {byte}"
        ))),
    }
}

fn read_count(from: &mut impl Read) -> io::Result<u32> {
    let count = read_u32(from)?;
    if count > MAX_ENTRIES {
        return Err(invalid(format!(
            "a list holds at most {MAX_ENTRIES} entries, not {count}"
        )));
    }
    Ok(count)
}

fn write_count(to: &mut impl Write, tag: u8, count: usize) -> io::Result<()> {
    if count > MAX_ENTRIES as usize {
        return Err(invalid(format!(
            "a list holds at most {MAX_ENTRIES} entries, not {count}"
        )));
    }
    to.write_all(&[tag])?;
    to.write_all(&(count as u32).to_le_bytes())
}

fn read_id(from: &mut impl Read) -> io::Result<String> {
    let len = read_u8(from)? as usize;
    let mut bytes = vec![0u8; len];
    from.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| invalid("a blob id is UTF-8 text".to_owned()))
}

fn write_id(to: &mut impl Write, id: &str) -> io::Result<()> {
    let len = id.len();
    if len > 255 {
        return Err(invalid(format!(
            "a blob id holds at most 255 bytes, not {len}"
        )));
    }
    to.write_all(&[len as u8])?;
    to.write_all(id.as_bytes())
}

fn read_hash(from: &mut impl Read) -> io::Result<Hash32> {
    let mut bytes = [0u8; 32];
    from.read_exact(&mut bytes)?;
    crate::hex::encode(&bytes)
        .parse()
        .map_err(|e: String| invalid(e))
}

fn read_u8(from: &mut impl Read) -> io::Result<u8> {
    let mut buf = [0u8; 1];
    from.read_exact(&mut buf)?;
    Ok(buf[0])
}

fn read_u32(from: &mut impl Read) -> io::Result<u32> {
    let mut buf = [0u8; 4];
    from.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_u64(from: &mut impl Read) -> io::Result<u64> {
    let mut buf = [0u8; 8];
    from.read_exact(&mut buf)?;
    Ok(u64::from_le_bytes(buf))
}

#[cfg(test)]
mod tests;
