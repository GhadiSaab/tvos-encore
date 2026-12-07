//! A fake client making Soloist's calls, in its order, against the library
//! (in-process), with a fake Encore listening on the socket.

use pulse::context::*;
use pulse::stream::*;
use pulse::types::*;
use pulse::*;
use std::os::raw::{c_int, c_void};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn said(e: impl Into<String>) {
    EVENTS.lock().unwrap().push(e.into());
}

fn events() -> Vec<String> {
    EVENTS.lock().unwrap().clone()
}

unsafe extern "C" fn ctx_state(c: *mut c_void, ml: *mut c_void) {
    said(format!("ctx:{}", pa_context_get_state(c as *mut Context)));
    pa_threaded_mainloop_signal(ml as *mut _, 0);
}

unsafe extern "C" fn stream_state(s: *mut c_void, ml: *mut c_void) {
    said(format!("stream:{}", pa_stream_get_state(s as *mut Stream)));
    pa_threaded_mainloop_signal(ml as *mut _, 0);
}

unsafe extern "C" fn started(_: *mut c_void, ml: *mut c_void) {
    said("started");
    pa_threaded_mainloop_signal(ml as *mut _, 0);
}

unsafe extern "C" fn underflow(_: *mut c_void, ml: *mut c_void) {
    said("underflow");
    pa_threaded_mainloop_signal(ml as *mut _, 0);
}

unsafe extern "C" fn subscribed(_: *mut c_void, t: c_int, idx: u32, _: *mut c_void) {
    said(format!("sub:{t:#x}:{idx}"));
}

unsafe extern "C" fn success(_: *mut c_void, ok: c_int, _: *mut c_void) {
    said(format!("ok:{ok}"));
}

static VOLUME: Mutex<u32> = Mutex::new(0);

unsafe extern "C" fn sink_input(_: *mut c_void, i: *const SinkInputInfo, eol: c_int, _: *mut c_void) {
    if eol == 0 {
        *VOLUME.lock().unwrap() = pa_cvolume_avg(&(*i).volume);
    }
    said(format!("info:{eol}"));
}

/// Wait (lock held) until `cond`, as a client of a threaded mainloop does.
unsafe fn wait_for(ml: *mut mainloop::Mainloop, what: &str, cond: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < until, "waited for {what}: {:?}", events());
        pa_threaded_mainloop_unlock(ml);
        std::thread::sleep(Duration::from_millis(5));
        pa_threaded_mainloop_lock(ml);
    }
}

fn has(e: &str) -> bool {
    events().iter().any(|x| x == e)
}

#[test]
fn soloists_call_sequence_plays_through_the_socket() {
    let dir = std::env::temp_dir().join(format!("encore-pulse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Without Encore's socket: the context fails.
    std::env::remove_var(SOCKET_ENV);
    unsafe {
        let ml = pa_threaded_mainloop_new();
        let c = pa_context_new(pa_threaded_mainloop_get_api(ml), c"Soloist".as_ptr());
        pa_context_set_state_callback(c, Some(ctx_state), ml as *mut c_void);
        assert_eq!(pa_context_connect(c, std::ptr::null(), 0, std::ptr::null()), 0);
        assert_eq!(pa_threaded_mainloop_start(ml), 0);
        pa_threaded_mainloop_lock(ml);
        wait_for(ml, "failed", || has("ctx:5"));
        assert_eq!(pa_context_errno(c), PA_ERR_CONNECTIONREFUSED);
        pa_context_unref(c);
        pa_threaded_mainloop_unlock(ml);
        pa_threaded_mainloop_stop(ml);
        pa_threaded_mainloop_free(ml);
    }
    assert_eq!(events(), ["ctx:1", "ctx:2", "ctx:3", "ctx:5"]);
    EVENTS.lock().unwrap().clear();

    // Encore: reads what comes and says it.
    let path = dir.join("audio.sock");
    let listener = UnixListener::bind(&path).unwrap();
    std::env::set_var(SOCKET_ENV, &path);
    let (tx, rx) = mpsc::channel::<(u8, usize)>();
    std::thread::spawn(move || {
        // Two connections: control (HELLO) and the stream's data (START).
        for _ in 0..2 {
            let (mut conn, _) = listener.accept().unwrap();
            let tx = tx.clone();
            std::thread::spawn(move || {
                while let Ok((kind, payload)) = wire::read_msg(&mut conn) {
                    if kind == wire::START {
                        let (_, rate, ch) = wire::parse_start(&payload).unwrap();
                        assert_eq!((rate, ch), (44_100, 2));
                    }
                    if kind == wire::FLUSH {
                        assert_eq!(wire::u32_at(&payload, 4), Some(1), "generation 1 after the flush");
                    }
                    tx.send((kind, payload.len())).unwrap();
                    // Playing at a quarter of real time's wait.
                    if kind == wire::DATA {
                        std::thread::sleep(Duration::from_micros(payload.len() as u64 * 1_000_000 / 176_400 / 4));
                    }
                }
            });
        }
    });

    unsafe {
        let ml = pa_threaded_mainloop_new();
        let c = pa_context_new(pa_threaded_mainloop_get_api(ml), c"Soloist".as_ptr());
        pa_context_set_state_callback(c, Some(ctx_state), ml as *mut c_void);
        pa_context_connect(c, std::ptr::null(), 0, std::ptr::null());
        pa_threaded_mainloop_start(ml);
        pa_threaded_mainloop_lock(ml);
        wait_for(ml, "ready", || pa_context_get_state(c) == CONTEXT_READY);
        assert_eq!(events(), ["ctx:1", "ctx:2", "ctx:3", "ctx:4"]);

        pa_context_set_subscribe_callback(c, Some(subscribed), std::ptr::null_mut());
        let o = pa_context_subscribe(c, SUBSCRIPTION_MASK_SINK_INPUT, Some(success), std::ptr::null_mut());
        wait_for(ml, "subscribed", || pa_operation_get_state(o) == 1);
        pa_operation_unref(o);

        // A float stream, 44.1 kHz stereo, with properties.
        let p = pa_proplist_new();
        assert_eq!(pa_proplist_sets(p, c"media.role".as_ptr(), c"music".as_ptr()), 0);
        let spec = SampleSpec { format: SAMPLE_FLOAT32LE, rate: 44_100, channels: 2 };
        let s = pa_stream_new_with_proplist(c, c"Spotify".as_ptr(), &spec, std::ptr::null(), p as *mut c_void);
        pa_proplist_free(p);
        assert!(!s.is_null());
        pa_stream_set_state_callback(s, Some(stream_state), ml as *mut c_void);
        pa_stream_set_started_callback(s, Some(started), ml as *mut c_void);
        pa_stream_set_underflow_callback(s, Some(underflow), ml as *mut c_void);
        let attr = BufferAttr {
            maxlength: u32::MAX,
            tlength: pa_usec_to_bytes(500_000, &spec) as u32,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: u32::MAX,
        };
        assert_eq!(pa_stream_connect_playback(s, std::ptr::null(), &attr, 0, std::ptr::null(), std::ptr::null_mut()), 0);
        assert_eq!(pa_stream_get_state(s), STREAM_CREATING);
        wait_for(ml, "stream ready", || pa_stream_get_state(s) == STREAM_READY);

        // Fill it: writable_size paces.
        let chunk = vec![0u8; pa_usec_to_bytes(100_000, &spec)];
        let mut written = 0usize;
        while written < pa_usec_to_bytes(1_000_000, &spec) {
            let room = pa_stream_writable_size(s);
            assert!(room <= attr.tlength as usize);
            if room >= chunk.len() {
                assert_eq!(pa_stream_write(s, chunk.as_ptr() as *const c_void, chunk.len(), None, 0, 0), 0);
                written += chunk.len();
            } else {
                wait_for(ml, "room", || pa_stream_writable_size(s) >= chunk.len());
            }
        }
        wait_for(ml, "started", || has("started"));
        let t = &*pa_stream_get_timing_info(s);
        assert_eq!(t.write_index as usize, written);
        assert!(t.read_index <= t.write_index, "read {} write {}", t.read_index, t.write_index);
        let o = pa_stream_update_timing_info(s, Some(success), std::ptr::null_mut());
        wait_for(ml, "timing", || pa_operation_get_state(o) == 1);
        pa_operation_unref(o);
        let before = (*pa_stream_get_timing_info(s)).read_index;
        pa_threaded_mainloop_unlock(ml);
        std::thread::sleep(Duration::from_millis(100));
        pa_threaded_mainloop_lock(ml);
        assert!((*pa_stream_get_timing_info(s)).read_index > before, "the clock runs");

        // The volume, as Spotify sets it.
        let idx = pa_stream_get_index(s);
        let mut v = CVolume { channels: 0, values: [0; 32] };
        pa_cvolume_set(&mut v, 2, PA_VOLUME_NORM / 2);
        let o = pa_context_set_sink_input_volume(c, idx, &v, Some(success), std::ptr::null_mut());
        wait_for(ml, "volume", || pa_operation_get_state(o) == 1);
        pa_operation_unref(o);
        assert!(has(&format!("sub:{:#x}:{idx}", 0x12)), "{:?}", events());
        let o = pa_context_get_sink_input_info(c, idx, Some(sink_input), std::ptr::null_mut());
        wait_for(ml, "info", || has("info:1"));
        pa_operation_unref(o);
        assert_eq!(*VOLUME.lock().unwrap(), PA_VOLUME_NORM / 2);

        // Pause, a seek, go on.
        let o = pa_stream_cork(s, 1, Some(success), std::ptr::null_mut());
        pa_operation_unref(o);
        assert_eq!(pa_stream_is_corked(s), 1);
        let o = pa_stream_flush(s, None, std::ptr::null_mut());
        pa_operation_unref(o);
        let t = &*pa_stream_get_timing_info(s);
        assert_eq!(t.read_index, t.write_index, "flushed: nothing left to hear");
        let o = pa_stream_cork(s, 0, None, std::ptr::null_mut());
        pa_operation_unref(o);
        pa_stream_write(s, chunk.as_ptr() as *const c_void, chunk.len(), None, 0, 0);

        // Nothing more: it runs dry.
        EVENTS.lock().unwrap().retain(|e| e != "underflow");
        wait_for(ml, "underflow", || has("underflow"));

        assert_eq!(pa_stream_disconnect(s), 0);
        assert_eq!(pa_stream_get_state(s), STREAM_TERMINATED);
        pa_stream_unref(s);
        pa_context_disconnect(c);
        pa_context_unref(c);
        pa_threaded_mainloop_unlock(ml);
        pa_threaded_mainloop_stop(ml);
        pa_threaded_mainloop_free(ml);
    }

    // What Encore got: hello, the start, samples (S16: half the float
    // bytes, after the generation), the pause, the flush, more, the end.
    let got: Vec<(u8, usize)> = rx.iter().take_while(|(k, _)| *k != wire::END).collect();
    let kinds: Vec<u8> = got.iter().map(|(k, _)| *k).collect();
    assert_eq!(kinds[0], wire::HELLO);
    assert!(kinds.contains(&wire::START));
    assert!(got.iter().any(|&(k, n)| k == wire::DATA && n == 4 + 100_000 * 44_100 / 1_000_000 * 4), "{got:?}");
    let cork = kinds.iter().position(|k| *k == wire::CORK).expect("cork");
    let flush = kinds.iter().position(|k| *k == wire::FLUSH).expect("flush");
    let uncork = kinds.iter().position(|k| *k == wire::UNCORK).expect("uncork");
    assert!(cork < flush && flush < uncork, "{kinds:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn converts_to_s16() {
    let spec = SampleSpec { format: SAMPLE_FLOAT32LE, rate: 48_000, channels: 1 };
    let f: Vec<u8> = [1.0f32, -1.0, 0.5].iter().flat_map(|x| x.to_le_bytes()).collect();
    let out = convert(&spec, &f, 1.0);
    let s: Vec<i16> = out.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    assert_eq!(s, [32767, -32767, 16383]);
    let spec = SampleSpec { format: SAMPLE_S16LE, ..spec };
    let out = convert(&spec, &1000i16.to_le_bytes(), 0.125);
    assert_eq!(i16::from_le_bytes([out[0], out[1]]), 125);
}

#[test]
fn the_library_exports_what_soloist_imports() {
    // The cdylib next to this test's directory (target/<profile>/).
    let exe = std::env::current_exe().unwrap();
    let lib = exe.parent().unwrap().parent().unwrap().join("libpulse.so");
    // A workspace's `cargo test` doesn't always link the cdylib: build it.
    let built = std::process::Command::new(std::env::var("CARGO").unwrap_or("cargo".into()))
        .args(["build", "-p", "encore-pulse", "--lib"])
        .args(if exe.to_string_lossy().contains("/release/") { &["--release"][..] } else { &[][..] })
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .unwrap();
    assert!(built.success() && lib.exists(), "no {}", lib.display());
    let Ok(out) = std::process::Command::new("nm").args(["-D", "--defined-only"]).arg(&lib).output() else {
        eprintln!("no nm: skipped");
        return;
    };
    let syms = String::from_utf8_lossy(&out.stdout);
    for s in SYMBOLS {
        assert!(syms.lines().any(|l| l.ends_with(&format!(" T {s}"))), "{s} not exported by {}", lib.display());
    }
    let soname = std::process::Command::new("objdump").arg("-p").arg(&lib).output().unwrap();
    assert!(String::from_utf8_lossy(&soname.stdout).contains("SONAME               libpulse.so.0"));
}
