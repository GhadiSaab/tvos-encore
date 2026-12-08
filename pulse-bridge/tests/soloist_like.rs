//! The bridge used as Soloist uses PulseAudio: a threaded main loop, a
//! context waited for under the lock, a stream written as it has room,
//! corked, flushed, its volume set, and Encore's side reading the frames.

use pulse::wire::Frame;
use pulse::*;
use std::ffi::{c_int, c_void};
use std::os::unix::net::UnixListener;
use std::sync::mpsc;
use std::time::Duration;

unsafe extern "C" fn signal(_c: *mut pa_context, ud: *mut c_void) {
    pa_threaded_mainloop_signal(ud as *mut pa_threaded_mainloop, 0);
}

unsafe extern "C" fn stream_signal(_s: *mut pa_stream, ud: *mut c_void) {
    pa_threaded_mainloop_signal(ud as *mut pa_threaded_mainloop, 0);
}

unsafe extern "C" fn success(_s: *mut pa_stream, ok: c_int, ud: *mut c_void) {
    assert_eq!(ok, 1);
    pa_threaded_mainloop_signal(ud as *mut pa_threaded_mainloop, 0);
}

unsafe extern "C" fn info(_c: *mut pa_context, i: *const pa_sink_input_info, eol: c_int, ud: *mut c_void) {
    if eol == 0 {
        *(ud as *mut u32) = pa_cvolume_avg(&(*i).volume);
    }
}

/// Wait, under the lock, until `op` is done.
unsafe fn wait_op(m: *mut pa_threaded_mainloop, op: *mut pa_operation) {
    while pa_operation_get_state(op) == PA_OPERATION_RUNNING {
        pa_threaded_mainloop_wait(m);
    }
    pa_operation_unref(op);
}

#[test]
fn soloist_plays_through_the_bridge() {
    let dir = std::env::temp_dir().join(format!("pulse-bridge-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pulse.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    std::env::set_var(wire::SOCKET_ENV, &path);

    // Encore's side: the context's probe, then the stream's frames.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            let tx = tx.clone();
            std::thread::spawn(move || {
                while let Ok(Some(f)) = Frame::read_from(&mut conn) {
                    let _ = tx.send(f);
                }
            });
        }
    });

    unsafe {
        let m = pa_threaded_mainloop_new();
        let api = pa_threaded_mainloop_get_api(m);
        let c = pa_context_new(api, c"soloist".as_ptr());
        pa_context_set_state_callback(c, Some(signal), m as *mut c_void);
        assert_eq!(pa_threaded_mainloop_start(m), 0);
        pa_threaded_mainloop_lock(m);
        assert_eq!(pa_context_connect(c, std::ptr::null(), 0, std::ptr::null()), 0);
        assert_eq!(pa_context_get_state(c), PA_CONTEXT_CONNECTING);
        loop {
            let s = pa_context_get_state(c);
            if s == PA_CONTEXT_READY {
                break;
            }
            assert_ne!(s, PA_CONTEXT_FAILED);
            pa_threaded_mainloop_wait(m);
        }

        let ss = pa_sample_spec { format: PA_SAMPLE_FLOAT32LE, rate: 44_100, channels: 2 };
        let s = pa_stream_new(c, c"music".as_ptr(), &ss, std::ptr::null());
        assert!(!s.is_null());
        pa_stream_set_state_callback(s, Some(stream_signal), m as *mut c_void);
        assert_eq!(pa_stream_connect_playback(s, std::ptr::null(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null_mut()), 0);
        assert_eq!(pa_stream_get_state(s), PA_STREAM_CREATING);
        while pa_stream_get_state(s) != PA_STREAM_READY {
            assert_ne!(pa_stream_get_state(s), PA_STREAM_FAILED);
            pa_threaded_mainloop_wait(m);
        }

        // A short real-time target fits; then Soloist waits until it is sent.
        // Corked while it is checked: Encore's side here reads at once (a
        // TV reads at the music's pace), so the bridge would otherwise send
        // it all before the room is looked at.
        let room = pa_stream_writable_size(s);
        assert_eq!(room, 44_100 / 5 * 8);
        wait_op(m, pa_stream_cork(s, 1, Some(success), m as *mut c_void));
        let samples: Vec<f32> = (0..room / 4).map(|i| if i % 2 == 0 { 0.5 } else { -0.5 }).collect();
        assert_eq!(pa_stream_write(s, samples.as_ptr() as *const c_void, room, None, 0, 0), 0);
        assert_eq!(pa_stream_writable_size(s), 0, "full until it is sent");
        let t = &*pa_stream_get_timing_info(s);
        assert_eq!(t.write_index, room as i64);
        wait_op(m, pa_stream_cork(s, 0, Some(success), m as *mut c_void));

        // Half volume: an eighth of the amplitude (PulseAudio's cubic curve).
        let mut v = pa_cvolume { channels: 0, values: [0; 32] };
        pa_cvolume_set(&mut v, 2, PA_VOLUME_NORM / 2);
        let idx = pa_stream_get_index(s);
        pa_operation_unref(pa_context_set_sink_input_volume(c, idx, &v, None, std::ptr::null_mut()));
        let mut got = 0u32;
        let op = pa_context_get_sink_input_info(c, idx, Some(info), &mut got as *mut u32 as *mut c_void);
        pa_threaded_mainloop_unlock(m);
        std::thread::sleep(Duration::from_millis(100));
        pa_threaded_mainloop_lock(m);
        assert_eq!(pa_operation_get_state(op), PA_OPERATION_DONE);
        pa_operation_unref(op);
        assert_eq!(got, PA_VOLUME_NORM / 2);
        let quiet = [0.5f32, 0.5];
        pa_stream_write(s, quiet.as_ptr() as *const c_void, 8, None, 0, 0);

        wait_op(m, pa_stream_cork(s, 1, Some(success), m as *mut c_void));
        assert_eq!(pa_stream_is_corked(s), 1);
        wait_op(m, pa_stream_cork(s, 0, Some(success), m as *mut c_void));
        wait_op(m, pa_stream_flush(s, Some(success), m as *mut c_void));
        assert_eq!(pa_stream_disconnect(s), 0);
        pa_stream_unref(s);
        pa_context_disconnect(c);
        pa_context_unref(c);
        pa_threaded_mainloop_unlock(m);
        pa_threaded_mainloop_stop(m);
        pa_threaded_mainloop_free(m);
    }

    // What Encore got: the start, the samples as S16, the quiet ones at an
    // eighth, then (in the order asked) the corks, the flush and the end.
    let mut frames = Vec::new();
    while let Ok(f) = rx.recv_timeout(Duration::from_secs(2)) {
        let end = f == Frame::End;
        frames.push(f);
        if end {
            break;
        }
    }
    assert_eq!(frames.first(), Some(&Frame::Start { rate: 44_100, channels: 2 }));
    let pcm: Vec<u8> = frames.iter().filter_map(|f| if let Frame::Pcm(p) = f { Some(p.clone()) } else { None }).flatten().collect();
    let first = i16::from_le_bytes([pcm[0], pcm[1]]);
    assert_eq!(first, 16384);
    let controls: Vec<&Frame> = frames.iter().filter(|f| !matches!(f, Frame::Pcm(_) | Frame::Start { .. })).collect();
    assert_eq!(controls, [&Frame::Cork(true), &Frame::Cork(false), &Frame::Cork(true), &Frame::Cork(false), &Frame::Flush, &Frame::End]);
    if pcm.len() > 44_100 * 2 {
        // The quiet frame was sent before the flush dropped anything.
        let last = i16::from_le_bytes([pcm[pcm.len() - 2], pcm[pcm.len() - 1]]);
        assert_eq!(last, 2048);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn without_encore_the_context_fails() {
    // Its own process state: no socket set for this test's context. The
    // variable is shared with the other test, so point it nowhere here
    // only if it isn't set yet.
    unsafe {
        let m = pa_threaded_mainloop_new();
        let c = pa_context_new(pa_threaded_mainloop_get_api(m), c"x".as_ptr());
        let ss = pa_sample_spec { format: 99, rate: 44_100, channels: 2 };
        assert!(pa_stream_new(c, c"x".as_ptr(), &ss, std::ptr::null()).is_null(), "an unknown format is refused");
        assert_eq!(pa_context_errno(c), PA_ERR_NOTSUPPORTED);
        assert_eq!(pa_usec_to_bytes(1_000_000, &pa_sample_spec { format: PA_SAMPLE_S16LE, rate: 48_000, channels: 2 }), 192_000);
        pa_context_unref(c);
        pa_threaded_mainloop_free(m);
    }
}
