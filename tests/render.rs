//! Encore, run headless (no shell, no Soloist): made-up states (`*-demo`
//! steps) and made-up Soloist messages (`soloist:<file>`), drawn and
//! shot. What it asks of the shell and of Soloist is in its log.

use std::path::{Path, PathBuf};
use std::process::Command;

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];
const GROUND: [u8; 3] = [0x0B, 0x0D, 0x10];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("encore-render");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run `script` and shoot the screen: the picture and the log.
fn render(name: &str, script: &str) -> (PathBuf, String) {
    let out = dir().join(format!("{name}.png"));
    let data = dir().join(format!("data-{name}"));
    let _ = std::fs::remove_dir_all(&data);
    let run = Command::new(env!("CARGO_BIN_EXE_tvos-encore"))
        .args(["--headless", "--data", &data.to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .output()
        .expect("run tvos-encore");
    let log = String::from_utf8_lossy(&run.stderr).into_owned();
    assert!(run.status.success(), "{log}");
    (out, log)
}

/// What Soloist would send, in a file for a `soloist:` step.
fn message(name: &str, json: &str) -> String {
    let p = dir().join(format!("{name}.json"));
    std::fs::write(&p, json).unwrap();
    format!("soloist:{}", p.display())
}

/// The screen's pixels, RGB, 1920 × 1080.
fn load(png_path: &Path) -> Vec<u8> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(png_path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (1920, 1080));
    buf
}

fn at(buf: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * 1920 + x) * 3) as usize;
    [buf[i], buf[i + 1], buf[i + 2]]
}

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    at(&load(png_path), x, y)
}

/// Whether anything but the ground is drawn in the box from `a` to `b`.
fn ink(png_path: &Path, a: (u32, u32), b: (u32, u32)) -> bool {
    let buf = load(png_path);
    (a.1..b.1).any(|y| (a.0..b.0).any(|x| at(&buf, x, y) != GROUND))
}

#[test]
fn without_a_key_it_shows_the_code_and_offers_the_keyboard() {
    let (p, _) = render("setup", "");
    assert_eq!(pixel(&p, 1270, 230), [0xFF; 3], "the QR code's white panel");
    assert_eq!(pixel(&p, 1300, 260), [0; 3], "the code's corner is dark");
    assert_eq!(pixel(&p, 700, 660), FOCUS, "Type the key has the focus");
    // OK: the system keyboard, secret (never logged).
    let (_, log) = render("setup-type", "ok");
    let ask = log.lines().find(|l| l.contains(r#""type":"text-input""#)).expect(&log);
    assert!(ask.contains(r#""title":"Soloist key""#) && ask.contains(r#""secret":true"#), "{ask}");
}

#[test]
fn a_track_plays_with_its_cover_its_place_and_the_controls() {
    let (p, _) = render("playing", "playing-demo");
    assert_eq!(pixel(&p, 788, 745), FOCUS, "shuffle is focused first");
    assert_ne!(pixel(&p, 300, 500), GROUND, "the cover is drawn");
    // 1:23 of 3:35: the bar is filled to there and not beyond.
    let filled = 776 + (1048.0 * 83.0 / 215.0) as u32;
    assert_eq!(pixel(&p, filled - 10, 644), [0xF3, 0xF5, 0xF8], "played");
    assert_ne!(pixel(&p, filled + 10, 644), [0xF3, 0xF5, 0xF8], "to come");
    assert!(ink(&p, (1424, 270), (1700, 300)), "up next is listed");
}

#[test]
fn the_controls_ask_soloist() {
    // Shuffle (on: off), then play/pause (playing: pause), next, repeat.
    let (_, log) = render("controls", "playing-demo ok right right ok right ok right ok");
    let asked: Vec<&str> = log.lines().filter_map(|l| l.split("encore: ").nth(1)).collect();
    assert_eq!(asked, ["SetShuffle(false)", "Pause", "SkipNext", "SetRepeat(Context)"], "{log}");
    // The remote's media keys, from anywhere.
    let (_, log) = render("media-keys", "playing-demo play-pause fast-forward rewind");
    let asked: Vec<&str> = log.lines().filter_map(|l| l.split("encore: ").nth(1)).collect();
    assert_eq!(asked, ["Pause", "SkipNext", "SkipPrev"], "{log}");
}

#[test]
fn home_opens_recent_music_queue_and_spotify_links() {
    let (p, _) = render("home", "playing-demo back");
    assert_eq!(pixel(&p, 180, 320), FOCUS, "Open link is focused");
    assert!(ink(&p, (96, 450), (1720, 860)), "recent music is drawn");
    assert!(ink(&p, (96, 944), (1824, 1048)), "the mini player is drawn");

    // Recent card: details, then play its URI through Soloist.
    let (_, log) = render("recent-play", "playing-demo back right right right right ok ok");
    assert!(log.contains(r#"encore: PlayUri("spotify:track:demo1")"#), "{log}");

    // Queue: the first upcoming item opens as a detail page and plays.
    let (_, log) = render("queue-play", "playing-demo back right ok ok ok");
    assert!(log.contains(r#"encore: PlayUri("spotify:track:2")"#), "{log}");
    let (_, log) = render("queue-add", "playing-demo back right ok ok right ok");
    assert!(log.contains(r#"encore: AddToQueue("spotify:track:2")"#), "{log}");

    // A link is entered with the system keyboard, as an address.
    let (_, log) = render("open-link", "playing-demo back ok ok");
    let ask = log.lines().find(|line| line.contains(r#""type":"text-input""#)).expect(&log);
    assert!(ask.contains(r#""title":"Spotify link or URI""#), "{ask}");
    assert!(ask.contains(r#""layout":"address""#), "{ask}");
    let (_, log) = render("open-link-result", "playing-demo back ok ok link:https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy ok");
    assert!(log.contains(r#"encore: PlayUri("spotify:album:4aawyAB9vmqN3uQ7FjRGTy")"#), "{log}");
}

#[test]
fn soloist_s_messages_change_what_is_drawn() {
    // Paused by the phone: the big button is play, and OK on it plays.
    let paused = message("paused", r#"{"type":"playback_changed","status":"paused"}"#);
    let (_, log) = render("paused", &format!("playing-demo {paused} right right ok"));
    assert!(log.contains("encore: Play"), "{log}");
    // Another phone took over: back to waiting.
    let away = message("away", r#"{"type":"device_changed","is_active":false,"device_name":"Living room"}"#);
    let (p, _) = render("away", &format!("playing-demo {away}"));
    assert_eq!(pixel(&p, 300, 750), FOCUS, "waiting: Settings has the focus");
    assert_eq!(pixel(&p, 300, 500), GROUND, "no cover");
    // Something it doesn't know is ignored.
    let new = message("new", r#"{"type":"something_new","x":1}"#);
    let (p, _) = render("unknown", &format!("playing-demo {new}"));
    assert_eq!(pixel(&p, 788, 745), FOCUS);
}

#[test]
fn settings_rename_and_forget_after_asking() {
    let (p, log) = render("settings", "waiting-demo ok");
    assert_eq!(pixel(&p, 500, 300), FOCUS, "the first row");
    assert!(!log.contains("text-input"));
    let (_, log) = render("rename", "waiting-demo ok ok");
    let ask = log.lines().find(|l| l.contains(r#""type":"text-input""#)).expect(&log);
    assert!(ask.contains(r#""initial":"Living room""#), "{ask}");
    // Forget: the first OK only asks; Up or Back says no.
    for no in ["", "up", "back"] {
        let (_, log) = render("forget-no", &format!("waiting-demo ok down down ok {no}"));
        assert!(!log.contains("forgotten"), "{no}: {log}");
    }
    let (p, log) = render("forget", "waiting-demo ok down down ok ok");
    assert!(log.contains("The account was forgotten"), "{log}");
    assert_eq!(pixel(&p, 1270, 230), [0xFF; 3], "setting up again");
    // Back from settings: waiting again; Back there leaves.
    let (p, _) = render("settings-back", "waiting-demo ok back");
    assert_eq!(pixel(&p, 300, 750), FOCUS);
    let (_, log) = render("leave", "waiting-demo back");
    assert!(log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn trouble_is_said_with_a_way_out() {
    let (p, log) = render("failed", "failed-demo");
    assert_eq!(pixel(&p, 300, 670), FOCUS, "Try again");
    assert!(!log.contains("Retry"));
    // A refused key: set it again, from the phone; Back returns.
    let (p, _) = render("bad-key", "bad-key-demo ok");
    assert_eq!(pixel(&p, 1270, 230), [0xFF; 3], "the code again");
    let (p, _) = render("downloading", "downloading-demo");
    assert_eq!(pixel(&p, 100, 604), [0xF3, 0xF5, 0xF8], "busy");
    // An old build: a warning under what plays.
    let (p, _) = render("expiring", "expiring-demo");
    assert!(ink(&p, (96, 960), (900, 1000)), "the warning");
    let (p, _) = render("not-expiring", "playing-demo");
    assert!(!ink(&p, (96, 960), (900, 1000)), "no warning");
}
