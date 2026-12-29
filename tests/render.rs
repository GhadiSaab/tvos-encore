//! Encore, run headless (no shell, no Soloist, no network): made-up
//! states (`*-demo` steps), made-up Soloist messages (`soloist:<file>`)
//! and the keyboard's answers (`type:<text>`), drawn and shot. What it
//! asks of the shell and of Soloist is in its log.

use std::path::{Path, PathBuf};
use std::process::Command;

const FOCUS: [u8; 3] = [0xFF, 0xFF, 0xFF];
/// On the player's play button (its middle is the icon), on the menu's
/// Records, on the button of an album's page.
const PLAY: (u32, u32) = (1383, 776);
/// The same beside the DJ's button.
const DJ_PLAY: (u32, u32) = (1438, 776);
const RECORDS: (u32, u32) = (196, 80);
const PAGE_PLAY: (u32, u32) = (700, 470);
/// From a record to the menu's Search, and into the settings.
const SEARCH: &str = "up right right right right";
const SETTINGS: &str = "up right right right right right down";
// Matte's text colour (Chalk, #F2EEE7).
const TEXT: [u8; 3] = [0xF2, 0xEE, 0xE7];
const GREEN: [u8; 3] = [0x1D, 0xB9, 0x54];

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
    // The TV has no fonts but Encore's: nor does this one.
    let no_fonts = dir().join("no-fonts.conf");
    if !no_fonts.exists() {
        std::fs::write(&no_fonts, "<fontconfig></fontconfig>").unwrap();
    }
    let run = Command::new(env!("CARGO_BIN_EXE_tvos-encore"))
        .env("FONTCONFIG_FILE", &no_fonts)
        .args(["--headless", "--data", &data.to_string_lossy()])
        .args(["--script", &format!("{script} shot:{}", out.display())])
        .output()
        .expect("run tvos-encore");
    let log = String::from_utf8_lossy(&run.stderr).into_owned();
    assert!(run.status.success(), "{log}");
    (out, log)
}

/// What Encore asked Soloist, in order.
fn asked(log: &str) -> Vec<&str> {
    const COMMANDS: [&str; 10] = ["Play", "PlayUri(", "Pause", "SkipNext", "SkipPrev", "Seek(", "SetShuffle(", "SetRepeat(", "AddToQueue(", "Activate"];
    log.lines().filter_map(|l| l.split("asking Soloist: ").nth(1)).filter(|c| COMMANDS.iter().any(|k| c.starts_with(k))).collect()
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

fn pixel(png_path: &Path, x: u32, y: u32) -> [u8; 3] {
    let buf = load(png_path);
    let i = ((y * 1920 + x) * 3) as usize;
    [buf[i], buf[i + 1], buf[i + 2]]
}

fn focused(png_path: &Path, at: (u32, u32)) -> bool {
    pixel(png_path, at.0, at.1) == FOCUS
}

/// The text field the keyboard opened with.
fn keyboard(log: &str) -> &str {
    log.lines().find(|l| l.contains(r#""type":"text-input""#)).unwrap_or_else(|| panic!("no keyboard: {log}"))
}

#[test]
fn without_a_key_it_shows_the_code_and_offers_the_keyboard() {
    let (p, _) = render("setup", "");
    assert_eq!(pixel(&p, 1280, 216), FOCUS, "the QR code's white panel");
    assert_eq!(pixel(&p, 1300, 236), [0; 3], "the code's corner is dark");
    assert_eq!(pixel(&p, 700, 740), FOCUS, "Type the key has the focus");
    let (_, log) = render("setup-type", "ok");
    let ask = keyboard(&log);
    assert!(ask.contains(r#""title":"Soloist key""#) && ask.contains(r#""secret":true"#), "{ask}");
}

#[test]
fn a_phone_picking_the_tv_opens_now_playing() {
    let (p, _) = render("playing", "playing-demo");
    assert!(focused(&p, PLAY), "play/pause is focused");
    assert_ne!(pixel(&p, 470, 490), pixel(&p, 1500, 200), "the cover is drawn over the colours");
    // 1:23 of 3:35: the bar is filled to there and not beyond.
    let filled = 1190 + (634.0 * 83.0 / 215.0) as u32;
    assert_eq!(pixel(&p, filled - 10, 643), FOCUS, "played");
    assert_ne!(pixel(&p, filled + 10, 643), FOCUS, "to come");
}

#[test]
fn a_song_started_on_the_tv_keeps_now_playing_open_until_it_plays() {
    let shown = |name: &str, script: &str| {
        let (p, log) = render(name, script);
        assert!(log.contains("asking Soloist: PlayUri("), "{name}: {log}");
        focused(&p, PLAY)
    };
    let song = r#"{"uri":"spotify:track:nightdrive","entity_type":"track"}"#;
    // Nothing played yet. Soloist becomes the one playing first, then tells
    // what's next, the song, and that it plays.
    let on = message("start-on", r#"{"type":"device_changed","is_active":true,"device_name":"Living room"}"#);
    let next = message("start-next", r#"{"type":"queue_changed","previous":[],"upcoming":[]}"#);
    let track = message("start-track", &format!(r#"{{"type":"track_changed","item":{song}}}"#));
    let plays = message("start-plays", r#"{"type":"playback_changed","status":"playing"}"#);
    let start = "home-demo ok";
    assert!(shown("start", start));
    assert!(shown("start-on", &format!("{start} {on}")), "closed before the song came");
    assert!(shown("start-next", &format!("{start} {next}")), "closed before the TV was the one playing");
    assert!(shown("start-plays", &format!("{start} {next} {on} {track} {plays}")));
    // Something played: the TV isn't the one playing for a moment.
    let off = message("start-off", r#"{"type":"device_changed","is_active":false,"device_name":"Living room"}"#);
    assert!(shown("start-off", &format!("playing-demo back right right ok {off}")));
    // Back closes it all the same.
    assert!(!shown("start-back", &format!("{start} back {next}")));
}

#[test]
fn a_very_long_title_leaves_room_for_the_rest() {
    let title = "A very long title that goes on and on ".repeat(4);
    let song = format!(
        r#"{{"uri":"spotify:track:long","entity_type":"track","decorations":{{"identity":{{"name":"{title}"}},"creators":[{{"decorations":{{"identity":{{"name":"Mira"}}}}}}],"parent":{{"entity":{{"uri":"spotify:album:c","entity_type":"album","decorations":{{"identity":{{"name":"City Lights"}}}}}}}},"playback":{{"duration_ms":215000}}}}}}"#
    );
    // Now Playing: nothing written right above the bar.
    let plays = message("long-title", &format!(r#"{{"type":"track_changed","item":{song}}}"#));
    let (p, _) = render("long-title", &format!("playing-demo {plays}"));
    let buf = load(&p);
    let written = (604..636).any(|y| (1190..1420).any(|x| buf[(y * 1920 + x) * 3 + 1] > 0x80));
    assert!(!written, "the album's name runs into the bar");
    // Its page: the buttons stay above the list.
    let queue = message("long-title-next", &format!(r#"{{"type":"queue_changed","previous":[],"upcoming":[{{"uid":"0","source":"context","item":{song}}}]}}"#));
    let (p, _) = render("long-title-page", &format!("playing-demo menu {queue} ok"));
    assert!(focused(&p, PAGE_PLAY), "Play, where it always is");
}

#[test]
fn the_player_s_controls_ask_soloist() {
    let (_, log) = render("controls", "playing-demo left left ok right ok right ok right ok right ok");
    assert_eq!(asked(&log), ["SetShuffle(false)", "SkipPrev", "Pause", "SkipNext", "SetRepeat(Context)"], "{log}");
    // Up: the bar; Right seeks ten seconds on.
    let (_, log) = render("seek", "playing-demo up right");
    assert_eq!(asked(&log), ["Seek(93000)"], "{log}");
    // The remote's media keys, from anywhere.
    let (_, log) = render("media-keys", "playing-demo back play-pause fast-forward rewind");
    assert_eq!(asked(&log), ["Pause", "SkipNext", "SkipPrev"], "{log}");
}

#[test]
fn a_record_plays_where_it_is_and_down_opens_its_songs() {
    // The first record's sleeve, and the vinyl out of it, under the menu.
    let (p, _) = render("records", "home-demo");
    assert!(!focused(&p, RECORDS), "a record is focused, not the menu");
    let vinyl = pixel(&p, 930, 480);
    assert!(vinyl.iter().all(|&c| c < 0x60), "black vinyl beside the sleeve: {vinyl:?}");
    assert!(focused(&render("menu", "home-demo up").0, RECORDS));
    // OK: all of it plays.
    let (p, log) = render("record-ok", "home-demo ok");
    assert!(log.contains(r#"Context { context_uri: "spotify:album:citylights", offset_uri: "" }"#), "{log}");
    assert_eq!(asked(&log), ["Activate", r#"PlayUri("spotify:album:citylights")"#, "SetShuffle(false)"], "{log}");
    assert!(focused(&p, PLAY), "the player, before the music comes");
    // Down: its page.
    let (p, log) = render("record-songs", "home-demo right down");
    assert!(focused(&p, PAGE_PLAY));
    assert!(asked(&log).is_empty(), "{log}");
    // An artist opens: what to play is a choice.
    let (p, _) = render("artist-ok", "home-demo up right right down ok");
    assert!(focused(&p, PAGE_PLAY));
}

#[test]
fn ok_on_what_plays_opens_the_player_and_starts_nothing() {
    // The song that plays, then the playlist it plays from.
    for keys in ["ok", "right ok"] {
        let (p, log) = render(&format!("record-playing{}", keys.len()), &format!("playing-demo back {keys}"));
        assert!(focused(&p, PLAY), "{keys}");
        assert!(asked(&log).is_empty(), "{keys}: {log}");
    }
    // Paused, it goes on.
    let paused = message("record-paused", r#"{"type":"playback_changed","status":"paused"}"#);
    let (_, log) = render("record-paused", &format!("playing-demo {paused} back ok"));
    assert_eq!(asked(&log), ["Play"], "{log}");
}

#[test]
fn the_dj_starts_from_the_tv_and_talks_without_a_record() {
    let (p, log) = render("dj", "home-demo up left down ok");
    assert_eq!(asked(&log), ["Activate", r#"PlayUri("spotify:playlist:37i9dQZF1EYkqdzj48dyYq")"#], "{log}");
    assert!(focused(&p, DJ_PLAY), "the player, while the DJ comes");
    // It plays: OK goes back to it.
    let (p, log) = render("dj-again", "dj-demo back up left down ok");
    assert!(asked(&log).is_empty(), "{log}");
    assert!(focused(&p, DJ_PLAY));
    // What it says isn't a song to find among the records.
    let saved = walk(&dir().join("data-dj-again")).into_iter().any(|p| p.ends_with("recent-music"));
    assert!(!saved, "the DJ's words were remembered");
}

#[test]
fn the_dj_s_button_goes_to_its_next_words() {
    // Two songs, then it talks: the first press skips up to there. The one
    // after that, pressed while it looks, is the same one.
    let song = |n: u8| message(&format!("dj-song-{n}"), &format!(r#"{{"type":"track_changed","item":{{"uri":"spotify:track:{n}"}}}}"#));
    let words = message("dj-words", r#"{"type":"track_changed","item":{"uri":"spotify:media:words"}}"#);
    let (one, two, three) = (song(1), song(2), song(3));
    let (_, log) = render("dj-change", &format!("dj-song-demo left left ok {one} ok {two} {words} {three}"));
    assert_eq!(asked(&log), ["SkipNext"; 3], "{log}");
    // Another key: that is what the viewer wants.
    let (_, log) = render("dj-change-stops", &format!("dj-song-demo left left ok pause {one}"));
    assert_eq!(asked(&log), ["SkipNext", "Pause"], "{log}");
    // No shuffle or repeat: the last buttons are the heart and the queue.
    let (_, log) = render("dj-buttons", "dj-song-demo right right right right right left left ok");
    assert_eq!(asked(&log), ["SkipNext"], "{log}");
}

#[test]
fn a_guest_sees_none_of_the_account_s_music_and_leaves_nothing() {
    // The same record is in front for everyone in the demo's library.
    let (own, _) = render("own-records", "home-demo");
    let (guest, log) = render("guest", "guest-demo down ok");
    assert_ne!(load(&own), load(&guest), "the account's records show");
    assert!(asked(&log).is_empty(), "{log}");
    // What they play is theirs: there while they are, kept nowhere.
    let (p, _) = render("guest-plays", "guest-plays-demo");
    assert!(focused(&p, PLAY));
    let kept = walk(&dir().join("data-guest-plays")).into_iter().any(|p| p.ends_with("recent-music"));
    assert!(!kept, "a guest's song was remembered");
    // The menu has no search, library or mixes: after Records, Settings.
    let (p, _) = render("guest-menu", "guest-demo right");
    let (same, _) = render("guest-menu-end", "guest-demo right right right ok up");
    assert_eq!(load(&p), load(&same));
    let (dj, log) = render("guest-menu-dj", "guest-demo right left left down ok");
    assert_eq!(asked(&log).len(), 2, "the DJ is there for them: {log}");
    assert!(focused(&dj, DJ_PLAY));
    // The heart is the account's: it does nothing, and doesn't sign in.
    let (p, _) = render("guest-likes", "guest-plays-demo right right right ok left left left");
    assert!(focused(&p, PLAY), "still the player");
}

#[test]
fn a_key_brings_the_player_back_from_its_cover() {
    let (p, _) = render("resting", "resting-demo");
    assert!(!focused(&p, PLAY), "only the cover");
    // The first key does nothing else.
    let (p, log) = render("resting-key", "resting-demo ok");
    assert!(focused(&p, PLAY));
    assert!(asked(&log).is_empty(), "{log}");
    // A media key does what it says.
    let (_, log) = render("resting-next", "resting-demo fast-forward");
    assert_eq!(asked(&log), ["SkipNext"], "{log}");
}

#[test]
fn a_mix_played_here_joins_the_mixes() {
    let mix =
        r#"{"type":"context_changed","context":{"uri":"spotify:playlist:daily","entity_type":"playlist","decorations":{"identity":{"name":"Daily Mix 1"}}}}"#;
    let (_, log) = render("mix", &format!("playing-demo {} back up right down down ok", message("mix-context", mix)));
    assert_eq!(asked(&log), [r#"PlayUri("spotify:playlist:daily")"#, "SetShuffle(false)"], "{log}");
}

#[test]
fn a_song_in_the_library_plays_in_its_album() {
    // On repeat, the last shelf.
    let on_repeat = "library-demo down down down down down";
    let (_, log) = render("library-song", &format!("{on_repeat} ok"));
    assert!(log.contains(r#"Context { context_uri: "spotify:album:citylights", offset_uri: "spotify:track:nightdrive" }"#), "{log}");
    // Menu on a song: up next.
    let (_, log) = render("library-queue", &format!("{on_repeat} right menu"));
    assert_eq!(asked(&log), [r#"AddToQueue("spotify:track:morninglight")"#], "{log}");
}

#[test]
fn a_page_plays_from_any_song_and_shuffles() {
    let (_, log) = render("album-song", "album-demo down down ok");
    assert!(log.contains(r#"offset_uri: "spotify:track:t1citylights""#), "{log}");
    let (_, log) = render("album-shuffle", "album-demo right ok");
    assert_eq!(asked(&log), [r#"PlayUri("spotify:album:citylights")"#, "SetShuffle(true)"], "{log}");
    let (_, log) = render("album-queue", "album-demo down menu");
    assert_eq!(asked(&log), [r#"AddToQueue("spotify:track:t0citylights")"#], "{log}");
    // An artist: top songs as a list, then their albums open.
    let (_, log) = render("artist-play", "artist-demo ok");
    assert!(log.contains(r#"Uris { uris: ["spotify:track:nightdrive""#), "{log}");
    // Down to the end: the last album.
    let (p, _) = render("artist-album", &format!("artist-demo{} ok", " down".repeat(20)));
    assert!(focused(&p, PAGE_PLAY), "the album's Play button");
    // Back closes pages, one at a time.
    let (p, _) = render("album-back", "home-demo right right down back");
    assert!(load(&p) == load(&render("records-third", "home-demo right right").0), "the records again, where they were");
}

#[test]
fn a_song_s_album_has_a_name_signed_out() {
    let next = message(
        "signed-out-next",
        r#"{"type":"queue_changed","previous":[],"upcoming":[{"uid":"0","source":"context","item":{"uri":"spotify:track:t9","entity_type":"track","decorations":{"identity":{"name":"Song"},"creators":[{"decorations":{"identity":{"name":"Mira"}}}],"parent":{"entity":{"uri":"spotify:album:unknown","entity_type":"album","decorations":{"identity":{"name":"X"}}}},"playback":{"duration_ms":1000}}}}]}"#,
    );
    // Sign out in Settings; what comes next, its page, Album.
    let (p, log) = render("signed-out-album", &format!("playing-demo back {SETTINGS} down ok info {next} menu ok right right ok"));
    assert!(log.contains("Signed out of Spotify"), "{log}");
    let buf = load(&p);
    let title = (280..330).any(|y| (620..1000).any(|x| buf[(y * 1920 + x) * 3..][..3] == TEXT));
    assert!(title, "the album's page has no title");
}

#[test]
fn search_finds_music_and_opens_links() {
    let (_, log) = render("search-keyboard", &format!("playing-demo back {SEARCH} ok"));
    assert!(keyboard(&log).contains(r#""title":"Search Spotify or paste a link""#), "{log}");
    let (_, log) = render("search-song", &format!("playing-demo back {SEARCH} ok type:neon ok"));
    assert!(log.contains(r#"offset_uri: "spotify:track:neonrain""#), "{log}");
    // Signed out, nothing would ever come back: it says to sign in.
    let (_, log) = render("search-signed-out", &format!("waiting-demo {SEARCH} ok type:neon"));
    assert!(log.contains("Sign in to Spotify to search"), "{log}");
    let (_, log) = render("search-link", &format!("playing-demo back {SEARCH} ok type:https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy ok"));
    assert!(log.contains(r#"PlayUri("spotify:album:4aawyAB9vmqN3uQ7FjRGTy")"#), "{log}");
    // A recent search, again.
    let (_, log) = render("search-again", &format!("home-demo {SEARCH} down down ok ok"));
    assert!(log.contains(r#"offset_uri: "spotify:track:nightdrive""#), "{log}");
}

#[test]
fn a_link_opened_over_the_phone_s_code_closes_its_page() {
    let link = "open:spotify:album:citylights";
    // Signing in, and changing the key.
    let (_, log) = render("link-sign-in", &format!("account-demo {link}"));
    assert!(log.contains("the phone's page is closed"), "{log}");
    let (p, log) = render("link-change-key", &format!("waiting-demo {SETTINGS} down down ok {link}"));
    assert!(log.contains("the phone's page is closed"), "{log}");
    assert_ne!(pixel(&p, 1280, 216), FOCUS, "the code is gone");
}

#[test]
fn the_library_opens_liked_songs() {
    let (_, log) = render("library-liked", "library-demo down ok ok");
    assert!(log.contains(r#"Uris { uris: ["spotify:track:nightdrive""#), "{log}");
}

#[test]
fn soloist_s_messages_change_what_is_drawn() {
    // Paused by the phone: OK on play/pause plays.
    let paused = message("paused", r#"{"type":"playback_changed","status":"paused"}"#);
    let (_, log) = render("paused", &format!("playing-demo {paused} ok"));
    assert_eq!(asked(&log), ["Play"], "{log}");
    // Another phone took over: Now Playing closes.
    let away = message("away", r#"{"type":"device_changed","is_active":false,"device_name":"Living room"}"#);
    let (p, _) = render("away", &format!("playing-demo {away}"));
    assert!(!focused(&p, PLAY), "the records again");
    // Something it doesn't know is ignored.
    let new = message("new", r#"{"type":"something_new","x":1}"#);
    let (p, _) = render("unknown", &format!("playing-demo {new}"));
    assert!(focused(&p, PLAY));
}

#[test]
fn settings_rename_sign_in_and_forget_after_asking() {
    let settings = format!("waiting-demo {SETTINGS}");
    let (p, log) = render("settings", &settings);
    assert_eq!(pixel(&p, 800, 240), FOCUS, "the first row");
    assert!(!log.contains("text-input"));
    let (_, log) = render("rename", &format!("{settings} ok"));
    assert!(keyboard(&log).contains(r#""initial":"Living room""#), "{log}");
    // Sign in: a code for the phone, never a keyboard.
    let (p, log) = render("sign-in", &format!("{settings} down ok"));
    assert!(!log.contains("text-input"), "{log}");
    assert_eq!(pixel(&p, 1280, 216), FOCUS, "the QR code's white panel");
    // Forget: the first OK only asks; Up or Back says no.
    for no in ["", "up", "back"] {
        let (_, log) = render("forget-no", &format!("{settings} down down down ok {no}"));
        assert!(!log.contains("forgotten"), "{no}: {log}");
    }
    let (p, log) = render("forget", &format!("{settings} down down down ok ok"));
    assert!(log.contains("The account was forgotten"), "{log}");
    assert_eq!(pixel(&p, 1280, 216), FOCUS, "setting up again");
    // Back: the menu; Back on it leaves.
    let (_, log) = render("leave", "waiting-demo back back");
    assert!(log.contains(r#""type":"close""#), "{log}");
}

#[test]
fn an_account_spotify_refuses_is_told_to_add_it_under_user_management() {
    let (p, log) = render("not-listed", "not-listed-demo");
    assert!(!log.contains("panicked"), "{log}");
    let screen = load(&p);
    assert!((480..640).any(|y| (122..1400).any(|x| screen[(y * 1920 + x) * 3] > 200)), "it says so, in the middle");
}

#[test]
fn rows_gone_from_under_the_focus_leave_it_on_the_bar() {
    // The only record asks to pick the TV: picked, there are none.
    let picked = message("picked", r#"{"type":"auth_state","logged_in":true,"is_active":false,"device_name":"Living room"}"#);
    for key in ["left", "right", "up", "down", "ok", "menu", "back"] {
        let (p, log) = render(&format!("rows-gone-{key}"), &format!("not-listed-demo unpaired-demo {picked} {key}"));
        assert!(focused(&p, RECORDS), "{key}: the menu");
        assert!(!log.contains(r#""type":"close""#), "{key}: {log}");
    }
}

#[test]
fn trouble_is_said_with_a_way_out() {
    let (p, log) = render("failed", "failed-demo");
    assert_eq!(pixel(&p, 400, 660), FOCUS, "Try again");
    assert!(!log.contains("Retry"));
    let (p, _) = render("bad-key", "bad-key-demo ok");
    assert_eq!(pixel(&p, 1280, 216), FOCUS, "the code again");
    let (p, _) = render("downloading", "downloading-demo");
    assert_eq!(pixel(&p, 100, 604), TEXT, "busy");
    // Never paired: the first record says how.
    let (p, _) = render("pair", "waiting-demo");
    assert_eq!(pixel(&p, 150, 230), [0x1D, 0x8F, 0x4B], "its sleeve is green");
    // Words over the records, never on them: that one is green, words light.
    let (p, _) = render("card-note", "not-listed-demo unpaired-demo");
    let screen = load(&p);
    let words = |from: usize, to: usize| (from..to).any(|y| (130..600).any(|x| screen[(y * 1920 + x) * 3] > 120));
    assert!(!words(196, 230), "words on the sleeve");
    assert!(words(126, 194), "the words show over it");
}

#[test]
fn setting_up_stays_until_every_step_is_done() {
    // The key is in: the steps stay, with the code for the rest.
    let (p, log) = render("setup-key", "setup-key-demo");
    assert_eq!(pixel(&p, 1280, 216), FOCUS, "the code, for the phone's steps left");
    assert_eq!(pixel(&p, 106, 378), GREEN, "step 1 ticked");
    assert!(!log.contains("Key saved"), "no toast: the steps say it");
    // The phone's part done: pick the TV, no code.
    let (p, _) = render("setup-pick", "setup-pick-demo");
    assert_ne!(pixel(&p, 1280, 216), FOCUS, "no code once the phone's steps are done");
    // Picked: all set; OK goes to Home.
    let (p, _) = render("setup-done", "setup-done-demo");
    assert_eq!(pixel(&p, 106, 630), GREEN, "step 4 ticked");
    let (p, _) = render("setup-finish", "setup-done-demo ok up");
    assert!(focused(&p, RECORDS), "the records, and their menu");
    // Left for later: the records, how to pair first.
    let (p, _) = render("setup-later", "setup-key-demo back");
    assert_ne!(pixel(&p, 1280, 216), FOCUS, "setup left");
}

#[test]
fn the_phone_s_page_asks_only_for_what_is_left_and_closes_after() {
    // What became of the phone's page, in order, once each.
    let pages = |log: &str| {
        let mut p: Vec<String> = log.lines().filter_map(|l| l.split("encore: the phone's page ").nth(1)).map(String::from).collect();
        p.dedup();
        p
    };
    let both = "asks for: Steps { key: true, account: true }";
    let key = "asks for: Steps { key: true, account: false }";
    let sign_in = "asks for: Steps { key: false, account: true }";
    // Setting up, the key typed on the TV: the sign-in is left.
    let (_, log) = render("page-key-typed", "ok type:abcdefgh1234");
    assert_eq!(pages(&log), [both, sign_in], "{log}");
    // Something that isn't a key changes nothing.
    let (_, log) = render("page-not-a-key", "ok type:no");
    assert_eq!(pages(&log), [both], "{log}");
    // Left for later, signed out: nobody listens any more.
    let (_, log) = render("page-later", "setup-key-demo back");
    assert_eq!(pages(&log), [both, sign_in, "is closed"], "{log}");
    // Another key from Settings, signed out: only the key, then closed.
    let (_, log) = render("page-new-key", &format!("waiting-demo {SETTINGS} down down ok ok type:abcdefgh1234"));
    assert_eq!(pages(&log).split_off(pages(&log).len() - 2), [key, "is closed"], "{log}");
}

#[test]
fn a_song_named_in_arabic_has_a_title() {
    let song = message(
        "arabic",
        r#"{"type":"track_changed","item":{"uri":"spotify:track:a","entity_type":"track","decorations":{"identity":{"name":"كلامنتينا"},"creators":[{"decorations":{"identity":{"name":"Mira"}}}],"parent":{"entity":{"uri":"spotify:album:c","entity_type":"album","decorations":{"identity":{"name":"City Lights"}}}},"playback":{"duration_ms":215000}}}}"#,
    );
    let (p, log) = render("arabic", &format!("playing-demo {song}"));
    assert!(!log.contains("font didn't load"), "{log}");
    let buf = load(&p);
    let title = (330..480).any(|y| (1190..1820).any(|x| buf[(y * 1920 + x) * 3..][..3] == FOCUS));
    assert!(title, "no title");
}

#[test]
fn a_song_is_remembered_with_its_name_which_soloist_tells_after_its_uri() {
    // Soloist tells a new song's URI first, its name a moment later.
    let bare = message("track-bare", r#"{"type":"track_changed","item":{"uri":"spotify:track:later","entity_type":"track"}}"#);
    let named = message(
        "track-named",
        r#"{"type":"track_changed","item":{"uri":"spotify:track:later","entity_type":"track","decorations":{"identity":{"name":"Named Later"}}}}"#,
    );
    render("track-named", &format!("{bare} {named}"));
    let data = dir().join("data-track-named");
    let saved = walk(&data).into_iter().find(|p| p.ends_with("recent-music")).map(|p| std::fs::read_to_string(p).unwrap());
    let saved = saved.unwrap_or_else(|| panic!("nothing remembered in {}", data.display()));
    assert!(saved.contains("Named Later"), "{saved}");
    assert_eq!(saved.matches("spotify:track:later").count(), 1, "once, with its name: {saved}");
}

#[test]
fn forgetting_the_account_forgets_its_podcasts_too() {
    // An episode ten minutes in, then another: the first one's place is kept.
    let episode = |id: &str| {
        message(
            &format!("episode-{id}"),
            &format!(
                r#"{{"type":"playback_state","status":"playing","item":{{"uri":"spotify:episode:{id}","entity_type":"episode",
                "decorations":{{"identity":{{"name":"Episode {id}"}},"playback":{{"duration_ms":3600000}}}}}},"context":null,
                "position":{{"position_ms":600000,"timestamp_ms":0,"speed":1.0}},"volume":50,"is_active":true,
                "options":{{"shuffle":false,"repeat":"off","playback_speed":1.0,"modes":{{}}}},"available_actions":{{}}}}"#
            ),
        )
    };
    let playing = format!("waiting-demo {} {} back", episode("one"), episode("two"));
    let kept = |name: &str| walk(&dir().join(format!("data-{name}"))).into_iter().any(|p| p.ends_with("episode-progress"));
    render("episodes-kept", &playing);
    assert!(kept("episodes-kept"));
    let (_, log) = render("episodes-forgotten", &format!("{playing} {SETTINGS} down down down ok ok"));
    assert!(log.contains("The account was forgotten"), "{log}");
    assert!(!kept("episodes-forgotten"), "nothing left of them, even with one playing");
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            found.extend(walk(&p));
        } else {
            found.push(p);
        }
    }
    found
}
