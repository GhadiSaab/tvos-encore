//! What the library sends Encore on the Unix socket `$ENCORE_AUDIO_SOCKET`,
//! one connection per playback stream: messages of a kind byte, a
//! little-endian u32 length and the payload. Shared with the app
//! (`#[path]`), so both ends read the same definition.

use std::io::{self, Read, Write};

/// The stream opened: `rate` (u32) and `channels` (u16), little-endian.
pub const START: u8 = 1;
/// Samples: signed 16-bit little-endian, interleaved.
pub const DATA: u8 = 2;
/// Hold the sound (pause).
pub const CORK: u8 = 3;
/// Go on.
pub const UNCORK: u8 = 4;
/// Drop what was sent and not heard yet (a seek, another track).
pub const FLUSH: u8 = 5;
/// The stream ended.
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

pub fn start_payload(rate: u32, channels: u16) -> [u8; 6] {
    let mut p = [0u8; 6];
    p[..4].copy_from_slice(&rate.to_le_bytes());
    p[4..].copy_from_slice(&channels.to_le_bytes());
    p
}

pub fn parse_start(p: &[u8]) -> Option<(u32, u16)> {
    if p.len() != 6 {
        return None;
    }
    Some((u32::from_le_bytes([p[0], p[1], p[2], p[3]]), u16::from_le_bytes([p[4], p[5]])))
}
