//! Running Soloist: a child of Encore's, which dies with it (music stops
//! when the app closes, decision 0034), its data and cache in Encore's
//! data folder, our libpulse first on its library path, its WebSocket on
//! 127.0.0.1 at a port it picks and writes down.

use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How Soloist ended (its exit codes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    /// 10: the build is too old.
    Expired,
    /// The key was refused (said on its output).
    KeyRefused,
    Failed(String),
}

pub struct Paths {
    pub binary: PathBuf,
    /// Soloist's own data (credentials it keeps, ws.port) and cache.
    pub data: PathBuf,
    pub cache: PathBuf,
    /// The app's lib/ (libpulse.so.0).
    pub lib: Option<PathBuf>,
    /// A CA bundle: the box has none.
    pub certs: Option<PathBuf>,
    pub audio_socket: PathBuf,
    pub log: PathBuf,
}

pub struct Daemon {
    child: Child,
    pub ws: SocketAddr,
}

/// What on Soloist's output means the key was refused.
pub fn refused(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    (l.contains("api key") || l.contains("api-key") || l.contains("client id"))
        && ["invalid", "refused", "rejected", "unauthorized", "not valid", "denied"].iter().any(|w| l.contains(w))
}

impl Daemon {
    /// Start it and wait for its WebSocket. `on_line` gets what it says
    /// (also kept in `paths.log`).
    pub fn start(paths: &Paths, key: &str, name: &str, volume: u32, on_line: impl Fn(&str) + Send + Sync + 'static) -> Result<Daemon, Exit> {
        for d in [&paths.data, &paths.cache] {
            std::fs::create_dir_all(d).map_err(|e| Exit::Failed(e.to_string()))?;
        }
        let port_file = paths.data.join("ws.port");
        let _ = std::fs::remove_file(&port_file);
        let mut cmd = Command::new(&paths.binary);
        cmd.arg("--device-name")
            .arg(name)
            .arg("--data-dir")
            .arg(&paths.data)
            .arg("--cache-dir")
            .arg(&paths.cache)
            .arg("--initial-volume")
            .arg(volume.min(100).to_string())
            .arg("--ws")
            .arg("127.0.0.1:0")
            // Its only way to take the key: seen in /proc by the box's own
            // programs, never on the network.
            .arg("--api-key")
            .arg(key)
            .env("ENCORE_AUDIO_SOCKET", &paths.audio_socket)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(lib) = &paths.lib {
            let mut p = lib.as_os_str().to_owned();
            if let Some(old) = std::env::var_os("LD_LIBRARY_PATH") {
                p.push(":");
                p.push(old);
            }
            cmd.env("LD_LIBRARY_PATH", p);
        }
        if let Some(certs) = &paths.certs {
            cmd.env("SSL_CERT_FILE", certs).env("SPOTIFY_SSL_CERT_FILE", certs);
        }
        unsafe {
            cmd.pre_exec(|| {
                // Ends with Encore, however Encore ends.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|e| Exit::Failed(format!("Soloist didn't start: {e}")))?;
        let log = std::fs::File::create(&paths.log).ok().map(std::sync::Mutex::new);
        let log = std::sync::Arc::new(log);
        let on_line = std::sync::Arc::new(on_line);
        for out in [child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|o| Box::new(o) as _)]
            .into_iter()
            .flatten()
        {
            let (log, on_line) = (log.clone(), on_line.clone());
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(f) = log.as_ref() {
                        let _ = writeln!(f.lock().unwrap(), "{line}");
                    }
                    on_line(&line);
                }
            });
        }
        // It writes the port it took once it listens.
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(port) = std::fs::read_to_string(&port_file).ok().and_then(|p| p.trim().parse::<u16>().ok()) {
                return Ok(Daemon { child, ws: SocketAddr::from(([127, 0, 0, 1], port)) });
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(exit(status.code(), &paths.log));
            }
            if Instant::now() > until {
                let _ = child.kill();
                return Err(Exit::Failed("Soloist didn't open its connection".into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// It ended by itself: how.
    pub fn ended(&mut self, log: &Path) -> Option<Exit> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(exit(status.code(), log)),
            _ => None,
        }
    }

    pub fn stop(&mut self) {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

fn exit(code: Option<i32>, log: &Path) -> Exit {
    if code == Some(10) {
        return Exit::Expired;
    }
    let said = std::fs::read_to_string(log).unwrap_or_default();
    if said.lines().any(refused) {
        return Exit::KeyRefused;
    }
    let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(160).collect::<String>();
    Exit::Failed(match code {
        Some(c) => format!("Soloist stopped ({c}) {last}").trim().to_string(),
        None => "Soloist was stopped".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_refused_key() {
        assert!(refused("ERROR: Invalid API key"));
        assert!(refused("api-key rejected by server"));
        assert!(!refused("Connected, api key ok"));
    }

    #[test]
    fn exit_codes() {
        let log = std::env::temp_dir().join(format!("encore-daemon-{}.log", std::process::id()));
        std::fs::write(&log, "starting\nerror: the API key is invalid\n").unwrap();
        assert_eq!(exit(Some(10), &log), Exit::Expired);
        assert_eq!(exit(Some(1), &log), Exit::KeyRefused);
        std::fs::write(&log, "starting\nboom\n").unwrap();
        assert_eq!(exit(Some(1), &log), Exit::Failed("Soloist stopped (1) boom".into()));
        let _ = std::fs::remove_file(log);
    }
}
