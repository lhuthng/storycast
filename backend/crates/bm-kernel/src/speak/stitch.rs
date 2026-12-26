//! Planning and stitching speech chunks around a take's inline sound marks.

use crate::contracts::TakeMark;

const FADE_S: f32 = 0.020;
const KEEP_SILENCE_S: f32 = 0.020;
const SILENCE_DB: f32 = -45.0;

pub(crate) struct Chunk {
    pub start: usize,
    pub text: String,
    pub speakable: bool,
}

pub(crate) struct Plan {
    pub chunks: Vec<Chunk>,
    pub marks: Vec<(u32, usize)>,
}

pub(crate) struct Spoken {
    pub start: usize,
    pub wav: Vec<u8>,
}

pub(crate) struct Stitched {
    pub bytes: Vec<u8>,
    pub duration: f64,
    pub starts: Vec<(usize, f64)>,
}

fn quote_pair(first: char, last: char) -> bool {
    matches!(
        (first, last),
        ('"', '"') | ('\'', '\'') | ('“', '”') | ('‘', '’')
    )
}

fn is_closing(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '”' | '’' | ')' | ']' | '}' | '»' | '」' | '』'
    )
}

fn needs_comma(text: &str) -> bool {
    let trimmed = text.trim_end();
    let mut chars = trimmed.chars().rev();
    let Some(mut last) = chars.next() else {
        return false;
    };
    if is_closing(last) {
        if let Some(inner) = chars.next() {
            last = inner;
        }
    }
    !matches!(
        last,
        '.' | '!' | '?' | '…' | '。' | '！' | '？' | ',' | '，' | ';' | '；' | ':' | '：'
            | '–' | '—' | '―'
    )
}

pub(crate) fn plan(text: &str, marks: &[TakeMark]) -> Plan {
    let chars: Vec<char> = text.chars().collect();
    let mut front = 0usize;
    let mut back = 0usize;
    if chars.len() >= 2 && quote_pair(chars[0], chars[chars.len() - 1]) {
        front = 1;
        back = 1;
    }
    let body: Vec<char> = chars[front..chars.len() - back].to_vec();
    let len = body.len();
    let mut adjusted: Vec<(u32, usize)> = marks
        .iter()
        .map(|mark| (mark.cue, mark.offset.saturating_sub(front).min(len)))
        .collect();
    adjusted.sort_by_key(|(cue, offset)| (*offset, *cue));
    let mut boundaries: Vec<usize> = vec![0];
    for (_, offset) in &adjusted {
        if *offset > 0 && *offset < len && boundaries.last() != Some(offset) {
            boundaries.push(*offset);
        }
    }
    boundaries.push(len);
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut chunks = Vec::new();
    for (at, pair) in boundaries.windows(2).enumerate() {
        let start = pair[0];
        let end = pair[1].min(len);
        if start >= end {
            continue;
        }
        let raw: String = body[start..end].iter().collect();
        let speakable = raw.chars().any(|c| c.is_alphanumeric());
        let non_final = at + 1 < boundaries.len() - 1;
        let mut spoken = raw;
        if non_final && speakable && needs_comma(&spoken) {
            let len = spoken.trim_end().len();
            spoken.truncate(len);
            spoken.push(',');
        }
        chunks.push(Chunk {
            start,
            text: spoken,
            speakable,
        });
    }
    Plan {
        chunks,
        marks: adjusted,
    }
}

struct Pcm {
    rate: u32,
    channels: u16,
    frames: Vec<f32>,
}

impl Pcm {
    fn frame_count(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.frames.len() / self.channels as usize
        }
    }
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn parse_wav(bytes: &[u8]) -> Result<Pcm, String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a RIFF WAVE".to_owned());
    }
    let mut at = 12usize;
    let mut channels = 0u16;
    let mut rate = 0u32;
    let mut bits = 0u16;
    let mut kind = 0u16;
    let mut data: Option<&[u8]> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = read_u32(bytes, at + 4).ok_or("bad chunk size")? as usize;
        let body = at + 8;
        let end = body.checked_add(size).filter(|end| *end <= bytes.len());
        let Some(end) = end else {
            break;
        };
        if id == b"fmt " {
            if size < 16 {
                return Err("short fmt chunk".to_owned());
            }
            kind = read_u16(bytes, body).ok_or("bad fmt")?;
            channels = read_u16(bytes, body + 2).ok_or("bad fmt")?;
            rate = read_u32(bytes, body + 4).ok_or("bad fmt")?;
            bits = read_u16(bytes, body + 14).ok_or("bad fmt")?;
        } else if id == b"data" {
            data = Some(&bytes[body..end]);
        }
        at = end + (size % 2);
    }
    let data = data.ok_or("no data chunk")?;
    if channels == 0 || rate == 0 || bits == 0 {
        return Err("missing audio format".to_owned());
    }
    let bytes_per_sample = (bits / 8) as usize;
    if bytes_per_sample == 0 {
        return Err("unsupported bit depth".to_owned());
    }
    let frame_bytes = bytes_per_sample * channels as usize;
    let frames = data.len() / frame_bytes;
    let samples = frames * channels as usize;
    let mut out = Vec::with_capacity(samples);
    for i in 0..samples {
        let at = i * bytes_per_sample;
        let sample = match (kind, bits) {
            (1, 8) => (data[at] as f32 - 128.0) / 128.0,
            (1, 16) => i16::from_le_bytes([data[at], data[at + 1]]) as f32 / 32768.0,
            (1, 24) => {
                let raw = (data[at] as i32)
                    | ((data[at + 1] as i32) << 8)
                    | ((data[at + 2] as i32) << 16);
                let value = if raw & 0x80_0000 != 0 {
                    raw - 0x100_0000
                } else {
                    raw
                };
                value as f32 / 8_388_608.0
            }
            (1, 32) => i32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
                as f32
                / 2_147_483_648.0,
            (3, 32) => f32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]),
            _ => return Err(format!("unsupported WAV format {kind} with {bits} bits")),
        };
        out.push(sample);
    }
    Ok(Pcm {
        rate,
        channels,
        frames: out,
    })
}

fn write_wav(pcm: &Pcm) -> Vec<u8> {
    let data_len = pcm.frames.len() * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&pcm.channels.to_le_bytes());
    out.extend_from_slice(&pcm.rate.to_le_bytes());
    out.extend_from_slice(&(pcm.rate * pcm.channels as u32 * 2).to_le_bytes());
    out.extend_from_slice(&(pcm.channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for sample in &pcm.frames {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn silent_frame(pcm: &Pcm, frame: usize, threshold: f32) -> bool {
    let channels = pcm.channels as usize;
    let base = frame * channels;
    (0..channels).all(|c| pcm.frames[base + c].abs() < threshold)
}

fn trim_internal(pcm: &mut Pcm, leading: bool, trailing: bool) {
    let threshold = 10f32.powf(SILENCE_DB / 20.0);
    let keep = ((KEEP_SILENCE_S * pcm.rate as f32).round() as usize).max(1);
    let count = pcm.frame_count();
    if count == 0 {
        return;
    }
    let mut start = 0usize;
    let mut end = count;
    if leading {
        let Some(first) = (0..count).find(|&f| !silent_frame(pcm, f, threshold)) else {
            return;
        };
        start = first.saturating_sub(keep);
    }
    if trailing {
        let Some(last) = (0..count).rev().find(|&f| !silent_frame(pcm, f, threshold)) else {
            return;
        };
        end = (last + 1 + keep).min(count);
    }
    if start >= end {
        return;
    }
    let channels = pcm.channels as usize;
    pcm.frames = pcm.frames[start * channels..end * channels].to_vec();
}

pub(crate) fn stitch(spoken: Vec<Spoken>) -> Result<Stitched, String> {
    if spoken.is_empty() {
        return Err("the take has no speakable chunk".to_owned());
    }
    let mut parsed: Vec<(usize, Pcm)> = Vec::with_capacity(spoken.len());
    for chunk in spoken {
        let pcm = parse_wav(&chunk.wav).map_err(|why| format!("a chunk is not a WAV: {why}"))?;
        parsed.push((chunk.start, pcm));
    }
    let rate = parsed[0].1.rate;
    let channels = parsed[0].1.channels;
    for (_, pcm) in &parsed {
        if pcm.rate != rate || pcm.channels != channels {
            return Err("the chunks have different sample rates or channels".to_owned());
        }
    }
    let last = parsed.len() - 1;
    for (at, (_, pcm)) in parsed.iter_mut().enumerate() {
        trim_internal(pcm, at > 0, at < last);
    }
    let channel_count = channels as usize;
    let fade = ((FADE_S * rate as f32).round() as usize).max(1);
    let mut out: Vec<f32> = Vec::new();
    let mut starts: Vec<(usize, f64)> = Vec::with_capacity(parsed.len());
    let mut previous_frames = 0usize;
    for (at, (start_chars, pcm)) in parsed.iter().enumerate() {
        let frames = pcm.frame_count();
        let overlap = if at == 0 {
            0
        } else {
            fade.min(previous_frames).min(frames)
        };
        let start_frame = if at == 0 {
            0
        } else {
            out.len() / channel_count - overlap
        };
        starts.push((*start_chars, start_frame as f64 / rate as f64));
        if overlap == 0 {
            out.extend_from_slice(&pcm.frames);
        } else {
            for i in 0..overlap {
                let t = (i as f32 + 0.5) / overlap as f32;
                for channel in 0..channel_count {
                    let index = (start_frame + i) * channel_count + channel;
                    let incoming = pcm.frames[i * channel_count + channel];
                    out[index] = out[index] * (1.0 - t) + incoming * t;
                }
            }
            out.extend_from_slice(&pcm.frames[overlap * channel_count..]);
        }
        previous_frames = frames;
    }
    let total_frames = out.len() / channel_count;
    let duration = total_frames as f64 / rate as f64;
    let final_pcm = Pcm {
        rate,
        channels,
        frames: out,
    };
    Ok(Stitched {
        bytes: write_wav(&final_pcm),
        duration,
        starts,
    })
}
