//! Soloist itself: Spotify forbids passing it on, so Encore downloads it
//! from Spotify's CDN into its data folder, never ships it. A build stops
//! working 90 days after it was made: Encore checks for a newer one every
//! few days (cheaply, with the ETag), keeps the last good one until a new
//! one is verified, swaps them in one rename, and warns ahead when updates
//! keep failing.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_x86_64.tar.gz";
const DAY: u64 = 24 * 3600;
pub const CHECK_EVERY: u64 = 3 * DAY;
pub const LIFETIME: u64 = 90 * DAY;
/// Say it ahead, when a build has this long left.
pub const WARN_BEFORE: u64 = 14 * DAY;
/// The archive is about 20 MB; never more than this.
const LIMIT: u64 = 300 << 20;
/// What is kept from the archive (its licences stay with it).
const FILES: [&str; 3] = ["soloist", "CHANGELOG.md", "THIRD_PARTY_LICENSES.txt"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub etag: Option<String>,
    /// When the build was made (its Last-Modified), seconds since 1970.
    pub built: Option<u64>,
    /// The last time the CDN was asked, successfully.
    pub checked: u64,
    /// Checks that failed in a row.
    pub failures: u32,
}

#[derive(Debug)]
pub enum Fetch {
    NotModified,
    Body { bytes: Vec<u8>, etag: Option<String>, last_modified: Option<u64> },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The build kept is the latest.
    Current,
    /// A new one is in place.
    Installed,
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// `dir`: data/soloist.
    pub fn new(dir: PathBuf) -> Store {
        let s = Store { dir };
        // A swap cut short: the old build goes back.
        if !s.current().exists() && s.dir.join("old").exists() {
            let _ = std::fs::rename(s.dir.join("old"), s.current());
        }
        s
    }

    pub fn current(&self) -> PathBuf {
        self.dir.join("current")
    }

    /// The program, once one was installed.
    pub fn binary(&self) -> Option<PathBuf> {
        Some(self.current().join("soloist")).filter(|p| p.is_file())
    }

    pub fn meta(&self) -> Meta {
        std::fs::read(self.dir.join("meta.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, m: &Meta) {
        let _ = std::fs::create_dir_all(&self.dir);
        let tmp = self.dir.join("meta.json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec(m).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(tmp, self.dir.join("meta.json"));
        }
    }

    /// Time to ask the CDN (or nothing is installed).
    pub fn due(&self, now: u64) -> bool {
        self.binary().is_none() || now.saturating_sub(self.meta().checked) >= CHECK_EVERY
    }

    /// Days left before the build kept stops working, when that is soon.
    pub fn expiring(&self, now: u64) -> Option<u64> {
        let built = self.meta().built?;
        let end = built + LIFETIME;
        (end.saturating_sub(now) < WARN_BEFORE).then(|| end.saturating_sub(now) / DAY)
    }

    /// Ask with `fetch` (given the ETag kept) and install what is new.
    pub fn update(&self, now: u64, fetch: impl FnOnce(Option<&str>) -> Result<Fetch, String>) -> Result<Outcome, String> {
        let mut meta = self.meta();
        let etag = meta.etag.clone().filter(|_| self.binary().is_some());
        let result = fetch(etag.as_deref()).and_then(|f| match f {
            Fetch::NotModified => Ok((Outcome::Current, None)),
            Fetch::Body { bytes, etag, last_modified } => {
                self.install(&bytes)?;
                Ok((Outcome::Installed, Some((etag, last_modified))))
            }
        });
        match result {
            Ok((outcome, new)) => {
                if let Some((etag, built)) = new {
                    meta.etag = etag;
                    meta.built = built.or(Some(now));
                }
                meta.checked = now;
                meta.failures = 0;
                self.save(&meta);
                Ok(outcome)
            }
            Err(e) => {
                meta.failures += 1;
                self.save(&meta);
                Err(e)
            }
        }
    }

    /// Check the archive and put its build in place of the current one.
    pub fn install(&self, archive: &[u8]) -> Result<(), String> {
        let files = unpack(archive)?;
        let new = self.dir.join("new");
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(&new).map_err(|e| e.to_string())?;
        for (name, bytes) in &files {
            let path = new.join(name);
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            if name == "soloist" {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
            }
        }
        let old = self.dir.join("old");
        let _ = std::fs::remove_dir_all(&old);
        if self.current().exists() {
            std::fs::rename(self.current(), &old).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&new, self.current()).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    }
}

/// The files kept, from a gzipped tar: `soloist` must be an x86-64 ELF.
pub fn unpack(archive: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let gz = flate2::read::GzDecoder::new(archive);
    let mut tar = tar::Archive::new(gz.take(LIMIT));
    let mut out = Vec::new();
    for entry in tar.entries().map_err(|e| format!("not an archive: {e}"))? {
        let mut entry = entry.map_err(|e| format!("damaged archive: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        // At the root, or in one folder: kept by name only.
        if path.components().count() > 2 {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()).filter(|n| FILES.contains(n)) else { continue };
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| format!("damaged archive: {e}"))?;
        out.retain(|(n, _): &(String, Vec<u8>)| n != name);
        out.push((name.to_string(), bytes));
    }
    let bin = out.iter().find(|(n, _)| n == "soloist").ok_or("no soloist in the archive")?;
    if !is_x86_64_elf(&bin.1) {
        return Err("soloist isn't a program for this box".into());
    }
    Ok(out)
}

pub fn is_x86_64_elf(b: &[u8]) -> bool {
    // ELF, 64-bit, little-endian, executable or shared, x86-64.
    b.len() > 64 && &b[..4] == b"\x7fELF" && b[4] == 2 && b[5] == 1 && matches!(b[16], 2 | 3) && b[18] == 0x3E && b[19] == 0
}

/// GET the archive, unless `etag` is still current; `progress(bytes, total)`.
pub fn download(etag: Option<&str>, mut progress: impl FnMut(u64, Option<u64>)) -> Result<Fetch, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(30))
        .build();
    let mut req = agent.get(URL);
    if let Some(e) = etag {
        req = req.set("If-None-Match", e);
    }
    let r = req.call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("Spotify's server answered {code}"),
        ureq::Error::Transport(t) => format!("no connection to Spotify ({})", t.kind()),
    })?;
    if r.status() == 304 {
        return Ok(Fetch::NotModified);
    }
    let etag = r.header("ETag").map(String::from);
    let last_modified = r.header("Last-Modified").and_then(http_date);
    let total = r.header("Content-Length").and_then(|l| l.parse().ok());
    let mut reader = r.into_reader().take(LIMIT + 1);
    let mut bytes = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download cut short ({e})"))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() as u64 > LIMIT {
            return Err("download too large".into());
        }
        progress(bytes.len() as u64, total);
    }
    if total.is_some_and(|t| t != bytes.len() as u64) {
        return Err("download cut short".into());
    }
    Ok(Fetch::Body { bytes, etag, last_modified })
}

/// "Wed, 21 Oct 2015 07:28:00 GMT" in seconds since 1970.
pub fn http_date(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let [_, day, mon, year, time, ..] = parts[..] else { return None };
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|m| *m == mon)? as i64 + 1;
    let (d, y): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    let hms: Vec<i64> = time.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [h, mi, se] = hms[..] else { return None };
    // Days from civil (Howard Hinnant).
    let y2 = if month <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + se).ok()
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Where licences of the build kept are, for Settings' About text.
pub fn licences(store: &Store) -> Option<PathBuf> {
    Some(store.current().join("THIRD_PARTY_LICENSES.txt")).filter(|p| Path::new(p).exists())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A made-up archive: an ELF header that is no program at all.
    pub fn archive(elf: bool) -> Vec<u8> {
        let mut bin = vec![0u8; 128];
        if elf {
            bin[..4].copy_from_slice(b"\x7fELF");
            bin[4] = 2;
            bin[5] = 1;
            bin[16] = 3;
            bin[18] = 0x3E;
        }
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in [("soloist_release/soloist", &bin[..]), ("soloist_release/CHANGELOG.md", b"# 1.0"), ("soloist_release/evil/../../x", b"no")] {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            let _ = b.append_data(&mut h, name, data);
        }
        let tar = b.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &tar).unwrap();
        gz.finish().unwrap()
    }

    fn store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("encore-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn installs_a_verified_build_and_keeps_it_when_the_next_is_bad() {
        let s = store("install");
        assert!(s.due(1000));
        let out = s.update(1000, |etag| {
            assert_eq!(etag, None);
            Ok(Fetch::Body { bytes: archive(true), etag: Some("\"a\"".into()), last_modified: Some(500) })
        });
        assert_eq!(out, Ok(Outcome::Installed));
        let bin = s.binary().unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(s.current().join("CHANGELOG.md").exists());
        assert!(!s.current().join("x").exists());
        assert_eq!(s.meta(), Meta { etag: Some("\"a\"".into()), built: Some(500), checked: 1000, failures: 0 });
        assert!(!s.due(1000 + CHECK_EVERY - 1));

        // Next time: the ETag is sent; a bad archive changes nothing.
        let out = s.update(1000 + CHECK_EVERY, |etag| {
            assert_eq!(etag, Some("\"a\""));
            Ok(Fetch::Body { bytes: archive(false), etag: Some("\"b\"".into()), last_modified: None })
        });
        assert!(out.is_err());
        assert!(s.binary().is_some());
        assert_eq!(s.meta().failures, 1);
        assert_eq!(s.update(2000 + CHECK_EVERY, |_| Ok(Fetch::NotModified)), Ok(Outcome::Current));
        assert_eq!(s.meta().failures, 0);
    }

    #[test]
    fn warns_before_the_build_expires() {
        let s = store("expiry");
        s.update(0, |_| Ok(Fetch::Body { bytes: archive(true), etag: None, last_modified: Some(0) })).unwrap();
        assert_eq!(s.expiring(70 * DAY), None);
        assert_eq!(s.expiring(80 * DAY), Some(10));
        assert_eq!(s.expiring(95 * DAY), Some(0));
    }

    #[test]
    fn refuses_what_isnt_soloist() {
        assert!(unpack(b"not gzip").is_err());
        assert!(unpack(&archive(false)).is_err());
        assert_eq!(unpack(&archive(true)).unwrap().len(), 2);
    }

    #[test]
    fn reads_http_dates() {
        assert_eq!(http_date("Wed, 21 Oct 2015 07:28:00 GMT"), Some(1_445_412_480));
        assert_eq!(http_date("garbage"), None);
    }
}
