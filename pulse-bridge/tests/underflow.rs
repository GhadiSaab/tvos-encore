//! Soloist pauses and buffers again when told its sound ran out: it is told
//! once what it wrote has been played, not once it has been handed on.

use pulse::wire::Frame;
use pulse::*;
use std::ffi::c_void;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static UNDERFLOWS: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn underflow(_s: *mut pa_stream, _ud: *mut c_void) {
    UNDERFLOWS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn sound_runs_out_when_it_has_been_played() {
    let dir = std::env::temp_dir().join(format!("pulse-bridge-underflow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pulse.sock");
    let listener = UnixListener::bind(&path).unwrap();
    std::env::set_var(wire::SOCKET_ENV, &path);
    // Encore's side takes everything at once, as its buffers do at a start.
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            std::thread::spawn(move || while let Ok(Some(_)) = Frame::read_from(&mut conn) {});
        }
    });
    let told = |after: u64| {
        std::thread::sleep(Duration::from_millis(after));
        UNDERFLOWS.load(Ordering::SeqCst)
    };

    unsafe {
        let m = pa_threaded_mainloop_new();
        let c = pa_context_new(pa_threaded_mainloop_get_api(m), c"soloist".as_ptr());
        assert_eq!(pa_threaded_mainloop_start(m), 0);
        let locked = |f: &mut dyn FnMut()| {
            pa_threaded_mainloop_lock(m);
            f();
            pa_threaded_mainloop_unlock(m);
        };
        locked(&mut || assert_eq!(pa_context_connect(c, std::ptr::null(), 0, std::ptr::null()), 0));
        std::thread::sleep(Duration::from_millis(200));
        let ss = pa_sample_spec { format: PA_SAMPLE_S16LE, rate: 44_100, channels: 2 };
        let mut s = std::ptr::null_mut();
        locked(&mut || {
            assert_eq!(pa_context_get_state(c), PA_CONTEXT_READY);
            s = pa_stream_new(c, c"music".as_ptr(), &ss, std::ptr::null());
            pa_stream_set_underflow_callback(s, Some(underflow), std::ptr::null_mut());
            assert_eq!(pa_stream_connect_playback(s, std::ptr::null(), std::ptr::null(), 0, std::ptr::null(), std::ptr::null_mut()), 0);
        });
        let half_a_second = vec![0u8; 44_100 * 2];
        let write = || pa_stream_write(s, half_a_second.as_ptr() as *const c_void, half_a_second.len(), None, 0, 0);

        locked(&mut || assert_eq!(write(), 0));
        assert_eq!(told(200), 0, "handed on, not played yet");
        // Held: nothing plays, so nothing runs out.
        locked(&mut || pa_operation_unref(pa_stream_cork(s, 1, None, std::ptr::null_mut())));
        assert_eq!(told(700), 0, "held");
        locked(&mut || pa_operation_unref(pa_stream_cork(s, 0, None, std::ptr::null_mut())));
        assert_eq!(told(100), 0, "some is left");
        assert_eq!(told(500), 1, "played: told, once");

        // Emptied by a skip: Soloist knows, it isn't told.
        locked(&mut || {
            assert_eq!(write(), 0);
            pa_operation_unref(pa_stream_flush(s, None, std::ptr::null_mut()));
        });
        assert_eq!(told(700), 1);

        locked(&mut || {
            pa_stream_disconnect(s);
            pa_stream_unref(s);
            pa_context_disconnect(c);
            pa_context_unref(c);
        });
        pa_threaded_mainloop_stop(m);
        pa_threaded_mainloop_free(m);
    }
    let _ = std::fs::remove_dir_all(dir);
}
