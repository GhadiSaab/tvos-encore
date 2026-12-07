//! Soloist's sound, from our libpulse (pulse/) to the system player.
//!
//! The library connects to the socket here twice: a control connection
//! (pause, go on, seek, end: acted on at once) and one data connection per
//! stream (samples, read only as fast as the player takes them, which
//! paces Soloist). The player side is TV OS's audio stream
//! (`App::audio_start`, docs/apps/audio.md): asked for on the UI thread,
//! through `ui`, which answers with [`Bridge::started`] / [`Bridge::ended`].

// Some of it is the library's side only.
#[allow(dead_code)]
#[path = "../pulse/src/wire.rs"]
pub mod wire;

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// What the player is asked for, on the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Start { rate: u32, channels: u16 },
    Pause,
    Resume,
    Stop,
}

#[derive(Default)]
struct State {
    /// The stream being played (the newest wins).
    current: Option<u32>,
    corked: HashSet<u32>,
    /// Each stream's generation: samples of an older one are dropped.
    gens: HashMap<u32, u32>,
    /// The player's pipe, and how many times one was given.
    path: Option<String>,
    paths: u64,
    /// Why the last stream ended, if it couldn't play.
    error: Option<String>,
    closed: bool,
}

pub struct Bridge {
    st: Mutex<State>,
    cv: Condvar,
    ui: Box<dyn Fn(Ask) + Send + Sync>,
    socket: PathBuf,
}

impl Bridge {
    /// Listen at `socket` (in the app's data folder; replaced if there).
    pub fn listen(socket: &Path, ui: impl Fn(Ask) + Send + Sync + 'static) -> std::io::Result<Arc<Bridge>> {
        let _ = std::fs::remove_file(socket);
        let listener = UnixListener::bind(socket)?;
        let b = Arc::new(Bridge { st: Mutex::default(), cv: Condvar::new(), ui: Box::new(ui), socket: socket.to_path_buf() });
        let me = b.clone();
        std::thread::Builder::new().name("encore-bridge".into()).spawn(move || {
            for conn in listener.incoming() {
                let Ok(conn) = conn else { continue };
                if me.st.lock().unwrap().closed {
                    return;
                }
                let me = me.clone();
                let _ = std::thread::Builder::new().name("encore-relay".into()).spawn(move || me.serve(conn));
            }
        })?;
        Ok(b)
    }

    #[cfg(test)]
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The player opened the stream: its pipe.
    pub fn started(&self, path: String) {
        let mut st = self.st.lock().unwrap();
        st.path = Some(path);
        st.paths += 1;
        st.error = None;
        self.cv.notify_all();
    }

    /// The player's stream ended (`error`: it couldn't play).
    pub fn ended(&self, error: Option<String>) {
        let mut st = self.st.lock().unwrap();
        st.path = None;
        st.error = error;
        self.cv.notify_all();
    }

    /// Stop listening (the app is closing).
    pub fn close(&self) {
        self.st.lock().unwrap().closed = true;
        self.cv.notify_all();
        // Wakes the accept loop.
        let _ = UnixStream::connect(&self.socket);
        let _ = std::fs::remove_file(&self.socket);
    }

    fn serve(&self, mut conn: UnixStream) {
        match wire::read_msg(&mut conn) {
            Ok((wire::HELLO, _)) => self.control(conn),
            Ok((wire::START, p)) => {
                if let Some((id, rate, channels)) = wire::parse_start(&p) {
                    self.relay(conn, id, rate, channels);
                }
            }
            _ => {}
        }
    }

    fn control(&self, mut conn: UnixStream) {
        while let Ok((kind, p)) = wire::read_msg(&mut conn) {
            let Some(id) = wire::u32_at(&p, 0) else { continue };
            let mut st = self.st.lock().unwrap();
            let current = st.current == Some(id);
            let ask = match kind {
                wire::CORK => {
                    st.corked.insert(id);
                    current.then_some(Ask::Pause)
                }
                wire::UNCORK => {
                    st.corked.remove(&id);
                    current.then_some(Ask::Resume)
                }
                wire::FLUSH => {
                    st.gens.insert(id, wire::u32_at(&p, 4).unwrap_or(0));
                    // What the player holds is dropped with its stream; a
                    // write held up by a paused player fails and ends.
                    current.then_some(Ask::Stop)
                }
                wire::END => {
                    st.gens.remove(&id);
                    st.corked.remove(&id);
                    if current {
                        st.current = None;
                    }
                    current.then_some(Ask::Stop)
                }
                _ => None,
            };
            self.cv.notify_all();
            drop(st);
            if let Some(a) = ask {
                (self.ui)(a);
            }
        }
    }

    /// Ask the player for a stream and open its pipe: once the stream
    /// isn't paused (a new one would start playing).
    fn open(&self, id: u32, gen: u32, rate: u32, channels: u16) -> Option<tvos_app::audio::Writer> {
        let mut st = self.st.lock().unwrap();
        while st.corked.contains(&id) && st.current == Some(id) && !st.closed && st.gens.get(&id).copied().unwrap_or(0) == gen {
            st = self.cv.wait(st).unwrap();
        }
        if st.current != Some(id) || st.closed || st.gens.get(&id).copied().unwrap_or(0) != gen {
            return None;
        }
        let asked = st.paths;
        drop(st);
        (self.ui)(Ask::Start { rate, channels });
        let until = Instant::now() + Duration::from_secs(5);
        let mut st = self.st.lock().unwrap();
        while st.paths == asked && !st.closed {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                log::warn!("the player didn't open the stream");
                return None;
            }
            st = self.cv.wait_timeout(st, left).unwrap().0;
        }
        let path = st.path.clone()?;
        drop(st);
        let never = AtomicBool::new(false);
        match tvos_app::audio::Writer::open(&path, rate, channels, Duration::from_secs(5), &never) {
            Ok(w) => Some(w),
            Err(e) => {
                log::warn!("the player's stream: {e}");
                None
            }
        }
    }

    fn relay(&self, mut conn: UnixStream, id: u32, rate: u32, channels: u16) {
        log::info!("sound: stream {id}, {rate} Hz, {channels} channels");
        {
            let mut st = self.st.lock().unwrap();
            st.current = Some(id);
            st.gens.entry(id).or_insert(0);
        }
        // The generation the open pipe is for; `None`: none open.
        let mut writer: Option<(u32, tvos_app::audio::Writer)> = None;
        // A generation that couldn't be played: its samples are dropped.
        let mut failed: Option<u32> = None;
        let mut buf = Vec::new();
        loop {
            let mut head = [0u8; 5];
            if conn.read_exact(&mut head).is_err() {
                break;
            }
            let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
            if len > wire::MAX {
                break;
            }
            buf.resize(len, 0);
            if conn.read_exact(&mut buf).is_err() {
                break;
            }
            if head[0] != wire::DATA || len < 4 {
                continue;
            }
            let gen = wire::u32_at(&buf, 0).unwrap_or(0);
            let (current, latest) = {
                let st = self.st.lock().unwrap();
                (st.current, st.gens.get(&id).copied().unwrap_or(0))
            };
            if current != Some(id) {
                break;
            }
            if gen < latest || failed == Some(gen) {
                continue;
            }
            if writer.as_ref().is_none_or(|(g, _)| *g != gen) {
                writer = None;
                match self.open(id, gen, rate, channels) {
                    Some(w) => writer = Some((gen, w)),
                    None => {
                        failed = Some(gen);
                        continue;
                    }
                }
            }
            if let Some((_, w)) = writer.as_mut() {
                if w.write_bytes(&buf[4..]).is_err() {
                    // Stopped (a flush) or ended by the system: the next
                    // generation opens another.
                    writer = None;
                    failed = Some(gen);
                }
            }
        }
        let mut st = self.st.lock().unwrap();
        if st.current == Some(id) {
            st.current = None;
            drop(st);
            (self.ui)(Ask::Stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A fake player: makes the pipe the shell would, reads it, and says
    /// what it read.
    fn player(dir: &Path, n: u64) -> (String, mpsc::Receiver<Vec<u8>>) {
        let path = dir.join(format!("p{n}"));
        let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = mpsc::channel();
        let p = path.clone();
        std::thread::spawn(move || {
            let mut f = std::fs::File::open(&p).unwrap();
            let mut all = Vec::new();
            let _ = f.read_to_end(&mut all);
            let _ = tx.send(all);
        });
        (path.to_string_lossy().into_owned(), rx)
    }

    fn send(k: &mut UnixStream, kind: u8, p: &[u8]) {
        wire::write_msg(k, kind, p).unwrap();
    }

    #[test]
    fn plays_pauses_and_seeks() {
        let dir = std::env::temp_dir().join(format!("encore-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (asks_tx, asks) = mpsc::channel();
        let asks_tx = Mutex::new(asks_tx);
        let b = Bridge::listen(&dir.join("audio.sock"), move |a| asks_tx.lock().unwrap().send(a).unwrap()).unwrap();

        let mut control = UnixStream::connect(b.socket()).unwrap();
        send(&mut control, wire::HELLO, &[]);
        let mut data = UnixStream::connect(b.socket()).unwrap();
        send(&mut data, wire::START, &wire::start_payload(7, 44_100, 2));
        let mut chunk = 0u32.to_le_bytes().to_vec();
        chunk.extend_from_slice(&[1, 0, 2, 0]);
        send(&mut data, wire::DATA, &chunk);

        // The first samples ask for a stream; the player opens a pipe.
        assert_eq!(asks.recv_timeout(Duration::from_secs(5)).unwrap(), Ask::Start { rate: 44_100, channels: 2 });
        let (path, got) = player(&dir, 1);
        b.started(path);

        // Pause: at once, on the control connection.
        send(&mut control, wire::CORK, &wire::control_payload(7, None));
        assert_eq!(asks.recv_timeout(Duration::from_secs(5)).unwrap(), Ask::Pause);
        // A seek while paused: the stream is stopped...
        send(&mut control, wire::FLUSH, &wire::control_payload(7, Some(1)));
        assert_eq!(asks.recv_timeout(Duration::from_secs(5)).unwrap(), Ask::Stop);
        b.ended(None);
        // ...samples of before the seek are dropped, those after wait
        // for the pause to end.
        send(&mut data, wire::DATA, &chunk);
        let mut after = 1u32.to_le_bytes().to_vec();
        after.extend_from_slice(&[3, 0, 4, 0]);
        send(&mut data, wire::DATA, &after);
        assert!(asks.recv_timeout(Duration::from_millis(200)).is_err(), "nothing while paused");
        send(&mut control, wire::UNCORK, &wire::control_payload(7, None));
        assert_eq!(asks.recv_timeout(Duration::from_secs(5)).unwrap(), Ask::Resume);
        assert_eq!(asks.recv_timeout(Duration::from_secs(5)).unwrap(), Ask::Start { rate: 44_100, channels: 2 });
        let (path2, got2) = player(&dir, 2);
        b.started(path2);

        // The end.
        send(&mut control, wire::END, &wire::control_payload(7, None));
        assert_eq!(asks.recv_timeout(Duration::from_secs(5)).unwrap(), Ask::Stop);
        drop(data);

        // The first pipe: the WAV header and the first samples only.
        let first = got.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(&first[..4], b"RIFF");
        assert_eq!(&first[44..], &[1, 0, 2, 0]);
        let second = got2.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(&second[44..], &[3, 0, 4, 0]);
        b.close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
