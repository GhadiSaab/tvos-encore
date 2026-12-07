//! A minimal `libpulse.so.0` for Spotify Soloist (decision 0034 in TV OS).
//!
//! TV OS has no sound server: only its player makes sound. Soloist loads
//! libpulse with dlopen; Encore puts this library first on its
//! `LD_LIBRARY_PATH`, so Soloist's sound comes here and goes, over a Unix
//! socket, to Encore, which hands it to the system player's audio stream.
//!
//! Only what Soloist imports is here (the list is checked when packaging,
//! `tools/package.sh`), with libpulse's behaviour where Soloist can see it:
//! states in the same order, callbacks from the loop's thread with its lock
//! held, timing that says how much was really heard.

#![allow(clippy::missing_safety_doc)]

pub mod context;
pub mod mainloop;
pub mod stream;
pub mod types;
pub mod wire;

use mainloop::Mainloop;
use std::os::raw::{c_char, c_int};
use types::*;

/// Say `what` on stderr once (Encore keeps Soloist's stderr in its log).
pub fn log_once(what: &str) {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap();
    if !said.iter().any(|s| s == what) {
        eprintln!("encore-pulse: {what}");
        said.push(what.to_string());
    }
}

// pa_threaded_mainloop

#[no_mangle]
pub extern "C" fn pa_threaded_mainloop_new() -> *mut Mainloop {
    Box::into_raw(Mainloop::new())
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_free(m: *mut Mainloop) {
    if !m.is_null() {
        drop(Box::from_raw(m));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_start(m: *mut Mainloop) -> c_int {
    (*m).start()
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_stop(m: *mut Mainloop) {
    (*m).stop()
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_lock(m: *mut Mainloop) {
    (*m).lock()
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_unlock(m: *mut Mainloop) {
    (*m).unlock()
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_wait(m: *mut Mainloop) {
    (*m).wait()
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_signal(m: *mut Mainloop, _wait_for_accept: c_int) {
    (*m).signal()
}

#[no_mangle]
pub unsafe extern "C" fn pa_threaded_mainloop_get_api(m: *mut Mainloop) -> *mut MainloopApi {
    &mut (*m).api
}

// Volumes

#[no_mangle]
pub unsafe extern "C" fn pa_cvolume_avg(v: *const CVolume) -> PaVolume {
    let v = &*v;
    let n = (v.channels as usize).min(PA_CHANNELS_MAX);
    if n == 0 {
        return 0;
    }
    (v.values[..n].iter().map(|x| *x as u64).sum::<u64>() / n as u64) as PaVolume
}

#[no_mangle]
pub unsafe extern "C" fn pa_cvolume_set(v: *mut CVolume, channels: u32, vol: PaVolume) -> *mut CVolume {
    let n = (channels as usize).min(PA_CHANNELS_MAX);
    (*v).channels = n as u8;
    let v2 = &mut *v;
    for x in v2.values[..n].iter_mut() {
        *x = vol;
    }
    v
}

// Property lists: kept, never read.

pub struct Proplist(Vec<(String, String)>);

#[no_mangle]
pub extern "C" fn pa_proplist_new() -> *mut Proplist {
    Box::into_raw(Box::new(Proplist(Vec::new())))
}

#[no_mangle]
pub unsafe extern "C" fn pa_proplist_free(p: *mut Proplist) {
    if !p.is_null() {
        drop(Box::from_raw(p));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pa_proplist_sets(p: *mut Proplist, key: *const c_char, value: *const c_char) -> c_int {
    if p.is_null() || key.is_null() || value.is_null() {
        return -1;
    }
    let k = std::ffi::CStr::from_ptr(key).to_string_lossy().into_owned();
    let v = std::ffi::CStr::from_ptr(value).to_string_lossy().into_owned();
    (*p).0.retain(|(x, _)| *x != k);
    (*p).0.push((k, v));
    0
}

// Time and sizes

#[no_mangle]
pub unsafe extern "C" fn pa_gettimeofday(tv: *mut Timeval) -> *mut Timeval {
    let mut t: libc::timeval = std::mem::zeroed();
    libc::gettimeofday(&mut t, std::ptr::null_mut());
    (*tv).tv_sec = t.tv_sec;
    (*tv).tv_usec = t.tv_usec;
    tv
}

#[no_mangle]
pub unsafe extern "C" fn pa_timeval_diff(a: *const Timeval, b: *const Timeval) -> PaUsec {
    let us = |t: &Timeval| t.tv_sec as i128 * 1_000_000 + t.tv_usec as i128;
    (us(&*a) - us(&*b)).unsigned_abs() as PaUsec
}

#[no_mangle]
pub unsafe extern "C" fn pa_usec_to_bytes(t: PaUsec, spec: *const SampleSpec) -> usize {
    (*spec).usec_to_bytes(t)
}

#[no_mangle]
pub extern "C" fn pa_strerror(error: c_int) -> *const c_char {
    let s: &'static std::ffi::CStr = match error {
        0 => c"OK",
        1 => c"Access denied",
        2 => c"Unknown command",
        3 => c"Invalid argument",
        6 => c"Connection refused",
        15 => c"Bad state",
        19 => c"Not supported",
        _ => c"Unknown error code",
    };
    s.as_ptr()
}

/// Every symbol Soloist imports from libpulse: `tools/package.sh` checks
/// that the built library exports them all.
pub const SYMBOLS: &[&str] = &[
    "pa_context_connect",
    "pa_context_disconnect",
    "pa_context_errno",
    "pa_context_get_sink_input_info",
    "pa_context_get_state",
    "pa_context_new",
    "pa_context_set_sink_input_volume",
    "pa_context_set_state_callback",
    "pa_context_set_subscribe_callback",
    "pa_context_subscribe",
    "pa_context_unref",
    "pa_cvolume_avg",
    "pa_cvolume_set",
    "pa_gettimeofday",
    "pa_operation_get_state",
    "pa_operation_unref",
    "pa_proplist_free",
    "pa_proplist_new",
    "pa_proplist_sets",
    "pa_stream_connect_playback",
    "pa_stream_cork",
    "pa_stream_disconnect",
    "pa_stream_flush",
    "pa_stream_get_index",
    "pa_stream_get_state",
    "pa_stream_get_timing_info",
    "pa_stream_is_corked",
    "pa_stream_new",
    "pa_stream_new_with_proplist",
    "pa_stream_set_started_callback",
    "pa_stream_set_state_callback",
    "pa_stream_set_underflow_callback",
    "pa_stream_unref",
    "pa_stream_update_timing_info",
    "pa_stream_writable_size",
    "pa_stream_write",
    "pa_strerror",
    "pa_threaded_mainloop_free",
    "pa_threaded_mainloop_get_api",
    "pa_threaded_mainloop_lock",
    "pa_threaded_mainloop_new",
    "pa_threaded_mainloop_signal",
    "pa_threaded_mainloop_start",
    "pa_threaded_mainloop_stop",
    "pa_threaded_mainloop_unlock",
    "pa_threaded_mainloop_wait",
    "pa_timeval_diff",
    "pa_usec_to_bytes",
];
