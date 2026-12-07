//! What the library sends Encore on the Unix socket `$ENCORE_AUDIO_SOCKET`:
//! messages of a kind byte, a little-endian u32 length and the payload. Shared with the app
//! (`#[path]`), so both ends read the same definition.

use std::io::{self, Read, Write};

// Two kinds of connection: one control connection per context, which
// opens with HELLO and is never held up (pause and seek act at once), and
// one data connection per stream, which the player's pace holds up.

/// First message of the control connection.
pub const HELLO: u8 = 10;
/// Data connection, first message: stream `id` (u32), `rate` (u32),
/// `channels` (u16).
pub const START: u8 = 1;
/// Data: generation (u32, see FLUSH), then samples: signed 16-bit
/// little-endian, interleaved. Samples of an older generation are dropped.
pub const DATA: u8 = 2;
/// Control: hold the sound of stream `id` (u32).
pub const CORK: u8 = 3;
/// Control: go on.
pub const UNCORK: u8 = 4;
/// Control: stream `id` (u32) drops what was sent and not heard yet (a
/// seek, another track); what comes next has generation `gen` (u32).
pub const FLUSH: u8 = 5;
/// Control: stream `id` (u32) ended.
pub const END: u8 = 6;

/// Messages bigger than this are refused (a second of 8 channels at
/// 192 kHz is 3 MB).
pub const MAX: usize = 4 << 20;

pub fn write_msg(w: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    w.write_all(&head)?;
    w.write_all(payload)
}

pub fn read_msg(r: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
    }
    let mut payload = vec![0; len];
    r.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

pub fn start_payload(id: u32, rate: u32, channels: u16) -> [u8; 10] {
    let mut p = [0u8; 10];
    p[..4].copy_from_slice(&id.to_le_bytes());
    p[4..8].copy_from_slice(&rate.to_le_bytes());
    p[8..].copy_from_slice(&channels.to_le_bytes());
    p
}

/// `(id, rate, channels)`
pub fn parse_start(p: &[u8]) -> Option<(u32, u32, u16)> {
    if p.len() != 10 {
        return None;
    }
    Some((u32_at(p, 0)?, u32_at(p, 4)?, u16::from_le_bytes([p[8], p[9]])))
}

pub fn u32_at(p: &[u8], at: usize) -> Option<u32> {
    let b = p.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// A control message's payload: the stream, and a generation for FLUSH.
pub fn control_payload(id: u32, gen: Option<u32>) -> Vec<u8> {
    let mut p = id.to_le_bytes().to_vec();
    if let Some(g) = gen {
        p.extend_from_slice(&g.to_le_bytes());
    }
    p
}
