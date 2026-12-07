//! What the bridge tells Encore, over a Unix socket (`ENCORE_PULSE_SOCKET`),
//! one connection per playback stream: frames of a kind byte, a
//! little-endian `u32` length and the payload.

use std::io::{self, Read, Write};

/// The environment variable with the socket's path.
pub const SOCKET_ENV: &str = "ENCORE_PULSE_SOCKET";

/// A frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A stream starts: what follows is interleaved S16LE at this rate.
    Start { rate: u32, channels: u16 },
    /// Samples, interleaved S16LE, a whole number of frames.
    Pcm(Vec<u8>),
    /// Held (`true`) or going on.
    Cork(bool),
    /// What was sent is dropped: a skip, a seek.
    Flush,
    /// The stream is over.
    End,
}

const START: u8 = 1;
const PCM: u8 = 2;
const CORK: u8 = 3;
const FLUSH: u8 = 4;
const END: u8 = 5;

/// The most a frame carries: more is a broken peer.
pub const MAX_FRAME: u32 = 1 << 20;

impl Frame {
    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, payload): (u8, std::borrow::Cow<[u8]>) = match self {
            Frame::Start { rate, channels } => {
                let mut p = rate.to_le_bytes().to_vec();
                p.extend_from_slice(&channels.to_le_bytes());
                (START, p.into())
            }
            Frame::Pcm(b) => (PCM, b.as_slice().into()),
            Frame::Cork(c) => (CORK, vec![*c as u8].into()),
            Frame::Flush => (FLUSH, Vec::new().into()),
            Frame::End => (END, Vec::new().into()),
        };
        let mut head = [0u8; 5];
        head[0] = kind;
        head[1..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        w.write_all(&head)?;
        w.write_all(&payload)
    }

    /// The next frame; `None` at the end of the connection.
    pub fn read_from(r: &mut impl Read) -> io::Result<Option<Frame>> {
        let mut head = [0u8; 5];
        match r.read_exact(&mut head) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }
        let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
        if len > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
        }
        let mut p = vec![0u8; len as usize];
        r.read_exact(&mut p)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "malformed frame");
        Ok(Some(match head[0] {
            START if p.len() == 6 => Frame::Start { rate: u32::from_le_bytes([p[0], p[1], p[2], p[3]]), channels: u16::from_le_bytes([p[4], p[5]]) },
            PCM => Frame::Pcm(p),
            CORK if p.len() == 1 => Frame::Cork(p[0] != 0),
            FLUSH => Frame::Flush,
            END => Frame::End,
            _ => return Err(bad()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_go_and_come_back() {
        let frames =
            [Frame::Start { rate: 44_100, channels: 2 }, Frame::Pcm(vec![1, 2, 3, 4]), Frame::Cork(true), Frame::Cork(false), Frame::Flush, Frame::End];
        let mut buf = Vec::new();
        for f in &frames {
            f.write_to(&mut buf).unwrap();
        }
        let mut r = buf.as_slice();
        for f in &frames {
            assert_eq!(Frame::read_from(&mut r).unwrap().as_ref(), Some(f));
        }
        assert_eq!(Frame::read_from(&mut r).unwrap(), None);
    }

    #[test]
    fn a_huge_frame_is_refused() {
        let mut buf = vec![PCM];
        buf.extend_from_slice(&(MAX_FRAME + 1).to_le_bytes());
        assert!(Frame::read_from(&mut buf.as_slice()).is_err());
    }
}
