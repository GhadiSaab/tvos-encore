//! Encore, run headless (no shell), with made-up states and a fake Soloist
//! (`fake_soloist`): never Spotify.

mod fake_soloist;

use std::path::{Path, PathBuf};
use std::process::Command;

const GROUND: [u8; 3] = [0x0B, 0x0D, 0x10];
const TEXT: [u8; 3] = [0xF3, 0xF5, 0xF8];
const ORANGE: [u8; 3] = [0xD9, 0x48, 0x0F];

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("encore-render");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run `script` and shoot the screen: the picture and what the app logged.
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

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    picture(png_path)(x, y)
}

/// The screen, decoded once: its pixels by place.
fn picture(png_path: &Path) -> impl Fn(u32, u32) -> [u8; 3] {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(png_path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (1920, 1080));
    move |x, y| {
        let i = ((y * 1920 + x) * 3) as usize;
        [buf[i], buf[i + 1], buf[i + 2]]
    }
}

/// A key held: the shell's event, repeated.
fn held(action: &str) -> String {
    let f = dir().join(format!("held-{action}.json"));
    std::fs::write(&f, format!(r#"{{"type":"action","action":"{action}","repeat":true}}"#)).unwrap();
    format!("event:{}", f.display())
}

#[test]
fn setup_shows_a_code_to_scan_and_the_download() {
    let (p, _) = render("setup", "setup-demo");
    // The code's white card, the bar's filled part, the ground.
    assert_eq!(pixel(&p, 1460, 255), [0xFF, 0xFF, 0xFF], "the code's card");
    assert_eq!(pixel(&p, 120, 697), TEXT, "the download's progress");
    assert_eq!(pixel(&p, 40, 40), GROUND);
}

#[test]
fn a_refused_key_goes_back_to_setup_and_says_so() {
    let (p, log) = render("refused", "key-demo refused");
    assert_eq!(pixel(&p, 1460, 255), [0xFF, 0xFF, 0xFF], "the code again");
    // The error line's red dot, bottom centre.
    let at = picture(&p);
    let dot = (600..1300).map(|x| at(x, 990)).find(|c| c[0] > 200 && c[1] < 150);
    assert!(dot.is_some(), "an error line at the bottom");
    assert!(!log.contains("demo-key"), "the key is never logged: {log}");
}

#[test]
fn ready_until_a_phone_picks_the_tv() {
    let fake = fake_soloist::start(false);
    let (p, _) = render("ready", &format!("fake:{}", fake.port));
    assert_eq!(pixel(&p, 960, 330), ORANGE, "Encore's mark");
    assert_eq!(fake.names()[..3], ["get_auth_state", "get_state", "get_queue"]);
}

#[test]
fn now_playing_shows_the_cover_on_its_colours() {
    let fake = fake_soloist::start(true);
    let (p, _) = render("playing", &format!("fake:{}", fake.port));
    // The cover (made up: blue to teal, a light disc), the backdrop not
    // the ground.
    let disc = pixel(&p, 535, 444);
    assert!(disc.iter().all(|c| *c > 220), "the cover's disc: {disc:?}");
    let cover = pixel(&p, 200, 760);
    assert!(cover[2] > cover[0] + 40, "the cover's blue: {cover:?}");
    assert_ne!(pixel(&p, 1800, 100), GROUND, "the backdrop");
    // Progress: 73 s of 214 s, bar from x 860 to 1760.
    assert_eq!(pixel(&p, 870, 525), TEXT, "played");
    assert_ne!(pixel(&p, 1700, 525), TEXT, "not yet played");
}

#[test]
fn ok_pauses_and_a_press_skips() {
    let fake = fake_soloist::start(true);
    render("pause", &format!("fake:{} ok", fake.port));
    assert!(fake.names().contains(&"pause".to_string()), "{:?}", fake.names());
    let fake = fake_soloist::start(true);
    render("next", &format!("fake:{} right wait:600", fake.port));
    assert!(fake.names().contains(&"skip_next".to_string()), "{:?}", fake.names());
}

#[test]
fn holding_right_seeks_instead_of_skipping() {
    let fake = fake_soloist::start(true);
    let h = held("right");
    render("seek", &format!("fake:{} right {h} {h} wait:600", fake.port));
    let names = fake.names();
    assert!(!names.contains(&"skip_next".to_string()), "{names:?}");
    let seek = fake.commands.lock().unwrap().iter().find(|c| c["command"] == "seek").cloned().expect("a seek");
    assert_eq!(seek["position_ms"], 83_000, "two steps of 5 s from 1:13");
}

#[test]
fn up_reaches_shuffle_and_down_the_queue() {
    let fake = fake_soloist::start(true);
    render("shuffle", &format!("fake:{} up left left ok", fake.port));
    let c = fake.commands.lock().unwrap().iter().find(|c| c["command"] == "set_shuffle").cloned().expect("shuffle");
    assert_eq!(c["enabled"], true);
    let fake = fake_soloist::start(true);
    let (p, _) = render("queue", &format!("fake:{} down right", fake.port));
    // The second card of the shelf has the focus ring.
    let at = picture(&p);
    assert!((340..360).any(|x| at(x, 860) == [0xFF, 0xFF, 0xFF]), "the focused card's ring");
    assert!((80..100).all(|x| at(x, 860) != [0xFF, 0xFF, 0xFF]), "not the first's");
}

#[test]
fn back_hides_the_controls_then_leaves() {
    let fake = fake_soloist::start(true);
    let (_, log) = render("back", &format!("fake:{} back", fake.port));
    assert!(!log.contains(r#""type":"close""#), "{log}");
    let (_, log) = render("back-twice", &format!("fake:{} back back", fake.port));
    assert!(log.contains("close"), "{log}");
}

#[test]
fn ambient_after_a_while_and_any_key_wakes() {
    let fake = fake_soloist::start(true);
    let (p, _) = render("ambient", &format!("fake:{} ambient", fake.port));
    // The big cover drifts; the controls are gone.
    assert_ne!(pixel(&p, 500, 450), GROUND);
    let fake = fake_soloist::start(true);
    let (_, _) = render("woken", &format!("fake:{} ambient ok", fake.port));
    assert!(!fake.names().contains(&"pause".to_string()), "waking does nothing else");
}

#[test]
fn played_here_goes_to_home() {
    let fake = fake_soloist::start(true);
    let (_, log) = render("home", &format!("fake:{}", fake.port));
    let publish = log.lines().rev().find(|l| l.contains(r#""type":"publish""#)).expect(&log);
    assert!(publish.contains("Recently played") && publish.contains("encore://play/spotify:playlist:p1"), "{publish}");
    assert!(publish.contains(".png"), "with its card: {publish}");
}

#[test]
fn a_recent_card_plays_it_again() {
    let fake = fake_soloist::start(true);
    render("replay", &format!("open:encore://play/spotify:album:a2 fake:{}", fake.port));
    let names = fake.names();
    let play = fake.commands.lock().unwrap().iter().find(|c| c["command"] == "play").cloned().unwrap_or_else(|| panic!("{names:?}"));
    assert_eq!(play["uri"], "spotify:album:a2");
}
