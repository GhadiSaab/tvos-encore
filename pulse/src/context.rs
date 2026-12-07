//! pa_context and pa_operation. The "server" is Encore: a context is ready
//! when `$ENCORE_AUDIO_SOCKET` names a socket; each stream connects to it.

use crate::mainloop::Mainloop;
use crate::stream::Stream;
use crate::types::*;
use crate::wire;
use std::os::raw::{c_char, c_int, c_void};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// Where Encore listens for sound: set by Encore when it starts Soloist.
pub const SOCKET_ENV: &str = "ENCORE_AUDIO_SOCKET";

pub struct Context {
    refs: usize,
    pub ml: *mut Mainloop,
    pub state: c_int,
    pub errno: c_int,
    state_cb: (ContextNotifyCb, *mut c_void),
    sub_cb: (ContextSubscribeCb, *mut c_void),
    subscribed: u32,
    pub socket: Option<PathBuf>,
    /// The control connection to Encore.
    pub control: Option<UnixStream>,
    pub streams: Vec<*mut Stream>,
}

pub struct Operation {
    refs: usize,
    pub state: c_int,
}

/// A new operation: one reference for the client, one for the task that
/// finishes it ([`finish`]).
pub fn op_new() -> *mut Operation {
    Box::into_raw(Box::new(Operation { refs: 2, state: OPERATION_RUNNING }))
}

pub unsafe fn finish(o: *mut Operation) {
    (*o).state = OPERATION_DONE;
    pa_operation_unref(o);
}

#[no_mangle]
pub unsafe extern "C" fn pa_operation_get_state(o: *mut Operation) -> c_int {
    if o.is_null() {
        return OPERATION_DONE;
    }
    (*o).state
}

#[no_mangle]
pub unsafe extern "C" fn pa_operation_unref(o: *mut Operation) {
    if o.is_null() {
        return;
    }
    (*o).refs -= 1;
    if (*o).refs == 0 {
        drop(Box::from_raw(o));
    }
}

pub unsafe fn ctx_ref(c: *mut Context) -> *mut Context {
    (*c).refs += 1;
    c
}

unsafe fn set_state(c: *mut Context, state: c_int) {
    if (*c).state == state {
        return;
    }
    (*c).state = state;
    if let (Some(cb), ud) = (*c).state_cb {
        cb(c as *mut c_void, ud);
    }
}

/// Tell subscribers that sink input `idx` changed (its volume).
pub unsafe fn notify_sink_input(c: *mut Context, idx: u32) {
    if (*c).subscribed & SUBSCRIPTION_MASK_SINK_INPUT == 0 {
        return;
    }
    if let (Some(cb), ud) = (*c).sub_cb {
        cb(c as *mut c_void, SUBSCRIPTION_EVENT_SINK_INPUT | SUBSCRIPTION_EVENT_CHANGE, idx, ud);
    }
}

pub unsafe fn defer(c: *mut Context, f: impl FnOnce(*mut Context) + 'static) {
    let c = ctx_ref(c);
    (*(*c).ml).defer(Box::new(move || {
        f(c);
        pa_context_unref(c);
    }));
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_new(api: *mut MainloopApi, _name: *const c_char) -> *mut Context {
    if api.is_null() || (*api).userdata.is_null() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Context {
        refs: 1,
        ml: (*api).userdata as *mut Mainloop,
        state: CONTEXT_UNCONNECTED,
        errno: PA_OK,
        state_cb: (None, std::ptr::null_mut()),
        sub_cb: (None, std::ptr::null_mut()),
        subscribed: 0,
        socket: None,
        control: None,
        streams: Vec::new(),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_unref(c: *mut Context) {
    if c.is_null() {
        return;
    }
    (*c).refs -= 1;
    if (*c).refs == 0 {
        drop(Box::from_raw(c));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_set_state_callback(c: *mut Context, cb: ContextNotifyCb, ud: *mut c_void) {
    (*c).state_cb = (cb, ud);
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_set_subscribe_callback(c: *mut Context, cb: ContextSubscribeCb, ud: *mut c_void) {
    (*c).sub_cb = (cb, ud);
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_get_state(c: *mut Context) -> c_int {
    (*c).state
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_errno(c: *mut Context) -> c_int {
    if c.is_null() {
        return PA_ERR_INVALID;
    }
    (*c).errno
}

/// As libpulse: CONNECTING at once, then AUTHORIZING, SETTING_NAME and
/// READY (or FAILED) from the loop.
#[no_mangle]
pub unsafe extern "C" fn pa_context_connect(c: *mut Context, _server: *const c_char, _flags: c_int, _api: *const c_void) -> c_int {
    if (*c).state != CONTEXT_UNCONNECTED {
        (*c).errno = PA_ERR_BADSTATE;
        return -1;
    }
    let socket = std::env::var_os(SOCKET_ENV).map(PathBuf::from);
    set_state(c, CONTEXT_CONNECTING);
    defer(c, move |c| {
        if (*c).state != CONTEXT_CONNECTING {
            return;
        }
        set_state(c, CONTEXT_AUTHORIZING);
        set_state(c, CONTEXT_SETTING_NAME);
        let control = socket.as_ref().and_then(|p| UnixStream::connect(p).ok()).filter(|mut k| wire::write_msg(&mut k, wire::HELLO, &[]).is_ok());
        match (socket, control) {
            (Some(p), Some(k)) => {
                (*c).socket = Some(p);
                (*c).control = Some(k);
                set_state(c, CONTEXT_READY);
            }
            _ => {
                crate::log_once("no sound: Encore isn't listening on ENCORE_AUDIO_SOCKET");
                (*c).errno = PA_ERR_CONNECTIONREFUSED;
                set_state(c, CONTEXT_FAILED);
            }
        }
    });
    0
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_disconnect(c: *mut Context) {
    if c.is_null() {
        return;
    }
    for s in (*c).streams.clone() {
        crate::stream::fail_or_end(s, STREAM_TERMINATED);
    }
    if let Some(k) = (*c).control.take() {
        let _ = k.shutdown(std::net::Shutdown::Both);
    }
    set_state(c, CONTEXT_TERMINATED);
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_subscribe(c: *mut Context, mask: u32, cb: ContextSuccessCb, ud: *mut c_void) -> *mut Operation {
    (*c).subscribed = mask;
    let o = op_new();
    defer(c, move |c| {
        if let Some(cb) = cb {
            cb(c as *mut c_void, 1, ud);
        }
        finish(o);
    });
    o
}

unsafe fn find(c: *mut Context, idx: u32) -> Option<*mut Stream> {
    (*c).streams.iter().copied().find(|s| (**s).index == idx)
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_get_sink_input_info(c: *mut Context, idx: u32, cb: SinkInputInfoCb, ud: *mut c_void) -> *mut Operation {
    let o = op_new();
    defer(c, move |c| {
        if let Some(cb) = cb {
            match find(c, idx) {
                Some(s) => {
                    let info = (*s).sink_input_info();
                    cb(c as *mut c_void, &info, 0, ud);
                    cb(c as *mut c_void, std::ptr::null(), 1, ud);
                }
                None => cb(c as *mut c_void, std::ptr::null(), -1, ud),
            }
        }
        finish(o);
    });
    o
}

#[no_mangle]
pub unsafe extern "C" fn pa_context_set_sink_input_volume(
    c: *mut Context,
    idx: u32,
    volume: *const CVolume,
    cb: ContextSuccessCb,
    ud: *mut c_void,
) -> *mut Operation {
    let found = find(c, idx);
    let ok = match (found, volume.is_null()) {
        (Some(s), false) => {
            (*s).set_volume(&*volume);
            true
        }
        _ => false,
    };
    let o = op_new();
    defer(c, move |c| {
        if let Some(cb) = cb {
            cb(c as *mut c_void, ok as c_int, ud);
        }
        if ok {
            notify_sink_input(c, idx);
        }
        finish(o);
    });
    o
}

/// Tell Encore about stream `id` on the control connection. Small and
/// read at once by Encore: never held up by the sound.
pub unsafe fn control(c: *mut Context, kind: u8, id: u32, gen: Option<u32>) {
    if let Some(k) = (*c).control.as_mut() {
        if wire::write_msg(k, kind, &wire::control_payload(id, gen)).is_err() {
            (*c).control = None;
        }
    }
}
