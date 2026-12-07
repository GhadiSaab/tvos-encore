//! pa_stream for playback. What the client writes is queued; a thread
//! converts it to S16LE (with the stream's volume) and sends it to Encore,
//! whose player reads it as fast as it plays: the socket fills up and
//! paces the queue, so `writable_size` paces the client as a sound server
//! would. Where playback is (`read_index`) is a clock started when sound
//! first reaches Encore, stopped by cork, underflow and flush.

use crate::context::{self, ctx_ref, defer, finish, op_new, Context, Operation};
use crate::types::*;
use crate::wire;
use std::collections::VecDeque;
use std::ffi::CString;
use std::io::Write;
use std::os::raw::{c_char, c_int, c_void};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

static NEXT_INDEX: AtomicU32 = AtomicU32::new(1);

/// PA_STREAM_START_CORKED
const START_CORKED: c_int = 0x0001;
/// What the queue holds by default, as libpulse's default tlength.
const DEFAULT_TARGET_USEC: u64 = 2_000_000;

enum Msg {
    Start,
    /// Samples, and the generation they belong to.
    Data(Vec<u8>, u32),
}

struct OutQ {
    msgs: VecDeque<Msg>,
    /// Bytes of `Data` in `msgs`.
    buffered: usize,
    /// Bytes taken by the sending thread (client bytes).
    sent: u64,
    gain: f32,
    closed: bool,
    /// Counts flushes: Encore drops samples of an older generation.
    gen: u32,
}

struct Out {
    q: Mutex<OutQ>,
    cv: Condvar,
}

pub struct Stream {
    refs: usize,
    ctx: *mut Context,
    pub state: c_int,
    pub index: u32,
    spec: SampleSpec,
    map: ChannelMap,
    name: CString,
    corked: bool,
    volume: CVolume,
    state_cb: (StreamNotifyCb, *mut c_void),
    started_cb: (StreamNotifyCb, *mut c_void),
    underflow_cb: (StreamNotifyCb, *mut c_void),
    out: Arc<Out>,
    socket: Option<UnixStream>,
    ticker: Option<usize>,
    target: usize,
    write_index: u64,
    /// The clock: `base` bytes played when it (re)started at `since`.
    base: u64,
    since: Option<Instant>,
    /// Sound is flowing: started was said, underflow not yet.
    flowing: bool,
    last_underflow: Option<Instant>,
    timing: TimingInfo,
}

impl Stream {
    fn bytes_played(&self) -> u64 {
        let frame = self.spec.frame_size() as u64;
        let ran = self.since.map_or(0, |t| {
            let bytes = t.elapsed().as_micros() * self.spec.bytes_per_second() as u128 / 1_000_000;
            bytes as u64 / frame * frame
        });
        let sent = self.out.q.lock().unwrap().sent;
        (self.base + ran).min(sent)
    }

    fn stop_clock(&mut self) {
        self.base = self.bytes_played();
        self.since = None;
    }

    pub fn sink_input_info(&self) -> SinkInputInfo {
        SinkInputInfo {
            index: self.index,
            name: self.name.as_ptr(),
            owner_module: u32::MAX,
            client: 0,
            sink: 0,
            sample_spec: self.spec,
            channel_map: self.map,
            volume: self.volume,
            buffer_usec: self.spec.bytes_to_usec(self.write_index - self.bytes_played()),
            sink_usec: 0,
            resample_method: c"".as_ptr(),
            driver: c"encore".as_ptr(),
            mute: 0,
            proplist: std::ptr::null_mut(),
            corked: self.corked as c_int,
            has_volume: 1,
            volume_writable: 1,
            format: std::ptr::null_mut(),
        }
    }

    pub fn set_volume(&mut self, v: &CVolume) {
        let avg = unsafe { crate::pa_cvolume_avg(v) };
        self.volume = *v;
        self.volume.channels = self.spec.channels;
        let n = self.spec.channels as usize;
        for i in 0..n.min(PA_CHANNELS_MAX) {
            self.volume.values[i] = if (i as u8) < v.channels { v.values[i] } else { avg };
        }
        self.out.q.lock().unwrap().gain = gain(avg);
    }

    fn push(&self, m: Msg) {
        let mut q = self.out.q.lock().unwrap();
        if let Msg::Data(d, _) = &m {
            q.buffered += d.len();
        }
        q.msgs.push_back(m);
        self.out.cv.notify_one();
    }

    /// The loop's look at the stream, every tick.
    unsafe fn tick(s: *mut Stream) {
        let st = &mut *s;
        if st.state != STREAM_READY || st.corked {
            return;
        }
        let sent = st.out.q.lock().unwrap().sent;
        match st.since {
            None if sent > st.base => {
                st.since = Some(Instant::now());
                if !st.flowing {
                    st.flowing = true;
                    if let (Some(cb), ud) = st.started_cb {
                        cb(s as *mut c_void, ud);
                    }
                }
            }
            Some(_) if st.bytes_played() >= sent => {
                st.stop_clock();
                if st.flowing && st.write_index == sent {
                    st.flowing = false;
                    st.last_underflow = Some(Instant::now());
                    if let (Some(cb), ud) = st.underflow_cb {
                        cb(s as *mut c_void, ud);
                    }
                }
            }
            _ => {}
        }
    }

    fn fill_timing(&mut self) {
        let mut tv = Timeval::default();
        unsafe { crate::pa_gettimeofday(&mut tv) };
        let read = self.bytes_played();
        self.timing = TimingInfo {
            timestamp: tv,
            synchronized_clocks: 1,
            sink_usec: 0,
            playing: (self.since.is_some() && !self.corked) as c_int,
            write_index: self.write_index as i64,
            read_index: read as i64,
            configured_sink_usec: self.spec.bytes_to_usec(self.target as u64),
            since_underrun: self.last_underflow.map_or(read as i64, |t| {
                self.spec.usec_to_bytes(t.elapsed().as_micros() as u64) as i64
            }),
            ..Default::default()
        };
    }
}

/// libpulse's software volume: cubic.
fn gain(v: PaVolume) -> f32 {
    let x = v as f32 / PA_VOLUME_NORM as f32;
    x * x * x
}

/// Client samples to S16LE, at `gain`.
pub fn convert(spec: &SampleSpec, data: &[u8], gain: f32) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut put = |x: f32| {
        let v = (x * gain).clamp(-32768.0, 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    };
    match spec.format {
        SAMPLE_S16LE => data.chunks_exact(2).for_each(|b| put(i16::from_le_bytes([b[0], b[1]]) as f32)),
        SAMPLE_FLOAT32LE => data.chunks_exact(4).for_each(|b| put(f32::from_le_bytes([b[0], b[1], b[2], b[3]]) * 32767.0)),
        SAMPLE_S32LE => data.chunks_exact(4).for_each(|b| put(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 65536.0)),
        _ => {}
    }
    out
}

fn sender(out: Arc<Out>, mut sock: UnixStream, spec: SampleSpec, id: u32) {
    loop {
        let (m, gain) = {
            let mut q = out.q.lock().unwrap();
            loop {
                if let Some(m) = q.msgs.pop_front() {
                    if let Msg::Data(d, _) = &m {
                        q.buffered -= d.len();
                        q.sent += d.len() as u64;
                    }
                    break (m, q.gain);
                }
                if q.closed {
                    return;
                }
                q = out.cv.wait(q).unwrap();
            }
        };
        let r = match m {
            Msg::Start => wire::write_msg(&mut sock, wire::START, &wire::start_payload(id, spec.rate, spec.channels as u16)),
            Msg::Data(d, gen) => {
                let mut p = gen.to_le_bytes().to_vec();
                p.extend_from_slice(&convert(&spec, &d, gain));
                wire::write_msg(&mut sock, wire::DATA, &p)
            }
        };
        if r.and_then(|_| sock.flush()).is_err() {
            // Encore went away: what is written from now on is dropped
            // (as if played, so the client isn't stuck).
            let mut q = out.q.lock().unwrap();
            q.closed = true;
            q.sent += q.buffered as u64;
            q.buffered = 0;
            q.msgs.clear();
            return;
        }
    }
}

/// End the stream: `state` FAILED or TERMINATED, said to the client.
pub unsafe fn fail_or_end(s: *mut Stream, state: c_int) {
    let st = &mut *s;
    if st.state == STREAM_TERMINATED || st.state == STREAM_FAILED {
        return;
    }
    if st.socket.is_some() {
        context::control(st.ctx, wire::END, st.index, None);
    }
    close(st);
    set_state(s, state);
}

unsafe fn close(st: &mut Stream) {
    {
        let mut q = st.out.q.lock().unwrap();
        q.closed = true;
        q.msgs.clear();
        q.buffered = 0;
    }
    st.out.cv.notify_all();
    if let Some(sock) = st.socket.take() {
        // Unblocks the sender if Encore isn't reading (paused): it ends.
        let _ = sock.shutdown(std::net::Shutdown::Both);
    }
    if let Some(id) = st.ticker.take() {
        (*(*st.ctx).ml).remove_ticker(id);
    }
    let me = st as *mut Stream;
    (*st.ctx).streams.retain(|x| *x != me);
}

unsafe fn set_state(s: *mut Stream, state: c_int) {
    (*s).state = state;
    if let (Some(cb), ud) = (*s).state_cb {
        cb(s as *mut c_void, ud);
    }
}

unsafe fn op_success(s: *mut Stream, cb: StreamSuccessCb, ud: *mut c_void, ok: bool) -> *mut Operation {
    let o = op_new();
    (*s).refs += 1;
    defer((*s).ctx, move |_| {
        if let Some(cb) = cb {
            cb(s as *mut c_void, ok as c_int, ud);
        }
        finish(o);
        pa_stream_unref(s);
    });
    o
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_new(c: *mut Context, name: *const c_char, ss: *const SampleSpec, map: *const ChannelMap) -> *mut Stream {
    pa_stream_new_with_proplist(c, name, ss, map, std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_new_with_proplist(
    c: *mut Context,
    name: *const c_char,
    ss: *const SampleSpec,
    map: *const ChannelMap,
    _p: *mut c_void,
) -> *mut Stream {
    if c.is_null() || ss.is_null() {
        return std::ptr::null_mut();
    }
    let spec = *ss;
    crate::log_once(&format!("stream: {} Hz, {} channels, format {}", spec.rate, spec.channels, spec.format));
    if spec.sample_size().is_none() || spec.channels == 0 || spec.channels > 8 || spec.rate == 0 || spec.rate > 192_000 {
        (*c).errno = PA_ERR_NOTSUPPORTED;
        return std::ptr::null_mut();
    }
    let map = if map.is_null() { ChannelMap { channels: spec.channels, map: [0; PA_CHANNELS_MAX] } } else { *map };
    let name = if name.is_null() { CString::default() } else { std::ffi::CStr::from_ptr(name).to_owned() };
    let mut volume = CVolume { channels: spec.channels, values: [0; PA_CHANNELS_MAX] };
    crate::pa_cvolume_set(&mut volume, spec.channels as u32, PA_VOLUME_NORM);
    let s = Box::into_raw(Box::new(Stream {
        refs: 1,
        ctx: ctx_ref(c),
        state: STREAM_UNCONNECTED,
        index: NEXT_INDEX.fetch_add(1, Ordering::Relaxed),
        spec,
        map,
        name,
        corked: false,
        volume,
        state_cb: (None, std::ptr::null_mut()),
        started_cb: (None, std::ptr::null_mut()),
        underflow_cb: (None, std::ptr::null_mut()),
        out: Arc::new(Out {
            q: Mutex::new(OutQ { msgs: VecDeque::new(), buffered: 0, sent: 0, gain: 1.0, closed: false, gen: 0 }),
            cv: Condvar::new(),
        }),
        socket: None,
        ticker: None,
        target: spec.usec_to_bytes(DEFAULT_TARGET_USEC),
        write_index: 0,
        base: 0,
        since: None,
        flowing: false,
        last_underflow: None,
        timing: TimingInfo::default(),
    }));
    (*c).streams.push(s);
    s
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_unref(s: *mut Stream) {
    if s.is_null() {
        return;
    }
    (*s).refs -= 1;
    if (*s).refs == 0 {
        close(&mut *s);
        let c = (*s).ctx;
        drop(Box::from_raw(s));
        context::pa_context_unref(c);
    }
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_connect_playback(
    s: *mut Stream,
    _dev: *const c_char,
    attr: *const BufferAttr,
    flags: c_int,
    volume: *const CVolume,
    _sync: *mut Stream,
) -> c_int {
    let st = &mut *s;
    let c = st.ctx;
    if st.state != STREAM_UNCONNECTED || (*c).state != CONTEXT_READY {
        (*c).errno = PA_ERR_BADSTATE;
        return -1;
    }
    if !attr.is_null() && (*attr).tlength != u32::MAX && (*attr).tlength > 0 {
        st.target = (*attr).tlength as usize;
    }
    if !volume.is_null() {
        st.set_volume(&*volume);
    }
    st.corked = flags & START_CORKED != 0;
    let sock = (*c).socket.as_ref().and_then(|p| UnixStream::connect(p).ok());
    set_state(s, STREAM_CREATING);
    st.refs += 1;
    let corked = st.corked;
    defer(c, move |_| {
        let st = &mut *s;
        if st.state == STREAM_CREATING {
            match sock.and_then(|k| k.try_clone().ok().map(|k2| (k, k2))) {
                Some((k, k2)) => {
                    st.socket = Some(k2);
                    st.push(Msg::Start);
                    if corked {
                        context::control(c, wire::CORK, st.index, None);
                    }
                    let (out, spec, id) = (st.out.clone(), st.spec, st.index);
                    let _ = std::thread::Builder::new().name("encore-pulse-out".into()).spawn(move || sender(out, k, spec, id));
                    let sp = SendStream(s);
                    st.ticker = Some((*(*c).ml).add_ticker(move || Stream::tick(sp.0)));
                    set_state(s, STREAM_READY);
                }
                None => {
                    (*c).errno = PA_ERR_CONNECTIONREFUSED;
                    fail_or_end(s, STREAM_FAILED);
                }
            }
        }
        pa_stream_unref(s);
    });
    0
}

struct SendStream(*mut Stream);

#[no_mangle]
pub unsafe extern "C" fn pa_stream_disconnect(s: *mut Stream) -> c_int {
    if (*s).state != STREAM_READY && (*s).state != STREAM_CREATING {
        (*(*s).ctx).errno = PA_ERR_BADSTATE;
        return -1;
    }
    fail_or_end(s, STREAM_TERMINATED);
    0
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_get_state(s: *mut Stream) -> c_int {
    (*s).state
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_get_index(s: *mut Stream) -> u32 {
    (*s).index
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_is_corked(s: *mut Stream) -> c_int {
    (*s).corked as c_int
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_set_state_callback(s: *mut Stream, cb: StreamNotifyCb, ud: *mut c_void) {
    (*s).state_cb = (cb, ud);
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_set_started_callback(s: *mut Stream, cb: StreamNotifyCb, ud: *mut c_void) {
    (*s).started_cb = (cb, ud);
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_set_underflow_callback(s: *mut Stream, cb: StreamNotifyCb, ud: *mut c_void) {
    (*s).underflow_cb = (cb, ud);
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_writable_size(s: *mut Stream) -> usize {
    let st = &*s;
    if st.state != STREAM_READY {
        (*st.ctx).errno = PA_ERR_BADSTATE;
        return usize::MAX;
    }
    let buffered = st.out.q.lock().unwrap().buffered;
    let frame = st.spec.frame_size();
    st.target.saturating_sub(buffered) / frame * frame
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_write(
    s: *mut Stream,
    data: *const c_void,
    nbytes: usize,
    free_cb: FreeCb,
    _offset: i64,
    _seek: c_int,
) -> c_int {
    let st = &mut *s;
    if st.state != STREAM_READY || (data.is_null() && nbytes > 0) {
        (*st.ctx).errno = if st.state != STREAM_READY { PA_ERR_BADSTATE } else { PA_ERR_INVALID };
        return -1;
    }
    if nbytes > 0 {
        let bytes = std::slice::from_raw_parts(data as *const u8, nbytes).to_vec();
        st.write_index += nbytes as u64;
        let gen = st.out.q.lock().unwrap().gen;
        st.push(Msg::Data(bytes, gen));
    }
    if let Some(f) = free_cb {
        f(data as *mut c_void);
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_cork(s: *mut Stream, b: c_int, cb: StreamSuccessCb, ud: *mut c_void) -> *mut Operation {
    let st = &mut *s;
    let cork = b != 0;
    if st.state == STREAM_READY && cork != st.corked {
        if cork {
            st.stop_clock();
        }
        st.corked = cork;
        context::control(st.ctx, if cork { wire::CORK } else { wire::UNCORK }, st.index, None);
    }
    op_success(s, cb, ud, st.state == STREAM_READY)
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_flush(s: *mut Stream, cb: StreamSuccessCb, ud: *mut c_void) -> *mut Operation {
    let st = &mut *s;
    if st.state == STREAM_READY {
        {
            let mut q = st.out.q.lock().unwrap();
            q.msgs.retain(|m| !matches!(m, Msg::Data(..)));
            q.buffered = 0;
            q.sent = st.write_index;
            q.gen += 1;
            context::control(st.ctx, wire::FLUSH, st.index, Some(q.gen));
        }
        st.base = st.write_index;
        st.since = None;
        st.flowing = false;
    }
    op_success(s, cb, ud, st.state == STREAM_READY)
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_update_timing_info(s: *mut Stream, cb: StreamSuccessCb, ud: *mut c_void) -> *mut Operation {
    (*s).fill_timing();
    op_success(s, cb, ud, (*s).state == STREAM_READY)
}

#[no_mangle]
pub unsafe extern "C" fn pa_stream_get_timing_info(s: *mut Stream) -> *const TimingInfo {
    // Always current: the timestamp says when.
    (*s).fill_timing();
    &(*s).timing
}
