//! PulseAudio's C types and constants, as libpulse 0.3 lays them out
//! (pulse/def.h, sample.h, volume.h, introspect.h).

use std::os::raw::{c_char, c_int, c_void};

pub type PaUsec = u64;
pub type PaVolume = u32;

pub const PA_VOLUME_NORM: PaVolume = 0x10000;
pub const PA_CHANNELS_MAX: usize = 32;

// pa_context_state_t
pub const CONTEXT_UNCONNECTED: c_int = 0;
pub const CONTEXT_CONNECTING: c_int = 1;
pub const CONTEXT_AUTHORIZING: c_int = 2;
pub const CONTEXT_SETTING_NAME: c_int = 3;
pub const CONTEXT_READY: c_int = 4;
pub const CONTEXT_FAILED: c_int = 5;
pub const CONTEXT_TERMINATED: c_int = 6;

// pa_stream_state_t
pub const STREAM_UNCONNECTED: c_int = 0;
pub const STREAM_CREATING: c_int = 1;
pub const STREAM_READY: c_int = 2;
pub const STREAM_FAILED: c_int = 3;
pub const STREAM_TERMINATED: c_int = 4;

// pa_operation_state_t
pub const OPERATION_RUNNING: c_int = 0;
pub const OPERATION_DONE: c_int = 1;

// Error codes (pa_error_code_t)
pub const PA_OK: c_int = 0;
pub const PA_ERR_INVALID: c_int = 3;
pub const PA_ERR_CONNECTIONREFUSED: c_int = 6;
pub const PA_ERR_BADSTATE: c_int = 15;
pub const PA_ERR_NOTSUPPORTED: c_int = 19;

// pa_subscription_event_type_t / mask
pub const SUBSCRIPTION_EVENT_SINK_INPUT: c_int = 0x0002;
pub const SUBSCRIPTION_EVENT_CHANGE: c_int = 0x0010;
pub const SUBSCRIPTION_MASK_SINK_INPUT: u32 = 0x0004;

// pa_sample_format_t: the ones a player sends.
pub const SAMPLE_S16LE: c_int = 3;
pub const SAMPLE_FLOAT32LE: c_int = 5;
pub const SAMPLE_S32LE: c_int = 7;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SampleSpec {
    pub format: c_int,
    pub rate: u32,
    pub channels: u8,
}

impl SampleSpec {
    /// Bytes per sample of one channel, for the formats this library plays.
    pub fn sample_size(&self) -> Option<usize> {
        match self.format {
            SAMPLE_S16LE => Some(2),
            SAMPLE_FLOAT32LE | SAMPLE_S32LE => Some(4),
            _ => None,
        }
    }

    pub fn frame_size(&self) -> usize {
        self.sample_size().unwrap_or(2) * self.channels.max(1) as usize
    }

    pub fn bytes_per_second(&self) -> u64 {
        self.frame_size() as u64 * self.rate as u64
    }

    pub fn usec_to_bytes(&self, usec: PaUsec) -> usize {
        let frames = usec as u128 * self.rate as u128 / 1_000_000;
        frames as usize * self.frame_size()
    }

    pub fn bytes_to_usec(&self, bytes: u64) -> PaUsec {
        let bps = self.bytes_per_second().max(1);
        (bytes as u128 * 1_000_000 / bps as u128) as PaUsec
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ChannelMap {
    pub channels: u8,
    pub map: [c_int; PA_CHANNELS_MAX],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CVolume {
    pub channels: u8,
    pub values: [PaVolume; PA_CHANNELS_MAX],
}

#[repr(C)]
pub struct BufferAttr {
    pub maxlength: u32,
    pub tlength: u32,
    pub prebuf: u32,
    pub minreq: u32,
    pub fragsize: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Timeval {
    pub tv_sec: libc::time_t,
    pub tv_usec: libc::suseconds_t,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TimingInfo {
    pub timestamp: Timeval,
    pub synchronized_clocks: c_int,
    pub sink_usec: PaUsec,
    pub source_usec: PaUsec,
    pub transport_usec: PaUsec,
    pub playing: c_int,
    pub write_index_corrupt: c_int,
    pub write_index: i64,
    pub read_index_corrupt: c_int,
    pub read_index: i64,
    pub configured_sink_usec: PaUsec,
    pub configured_source_usec: PaUsec,
    pub since_underrun: i64,
}

#[repr(C)]
pub struct SinkInputInfo {
    pub index: u32,
    pub name: *const c_char,
    pub owner_module: u32,
    pub client: u32,
    pub sink: u32,
    pub sample_spec: SampleSpec,
    pub channel_map: ChannelMap,
    pub volume: CVolume,
    pub buffer_usec: PaUsec,
    pub sink_usec: PaUsec,
    pub resample_method: *const c_char,
    pub driver: *const c_char,
    pub mute: c_int,
    pub proplist: *mut c_void,
    pub corked: c_int,
    pub has_volume: c_int,
    pub volume_writable: c_int,
    pub format: *mut c_void,
}

/// pa_mainloop_api: handed to pa_context_new. Soloist doesn't call into it
/// (none of its functions are among what it imports); only `userdata` is set.
#[repr(C)]
pub struct MainloopApi {
    pub userdata: *mut c_void,
    pub fns: [Option<unsafe extern "C" fn()>; 13],
}

pub type ContextNotifyCb = Option<unsafe extern "C" fn(c: *mut c_void, userdata: *mut c_void)>;
pub type ContextSuccessCb = Option<unsafe extern "C" fn(c: *mut c_void, success: c_int, userdata: *mut c_void)>;
pub type ContextSubscribeCb = Option<unsafe extern "C" fn(c: *mut c_void, t: c_int, idx: u32, userdata: *mut c_void)>;
pub type SinkInputInfoCb =
    Option<unsafe extern "C" fn(c: *mut c_void, i: *const SinkInputInfo, eol: c_int, userdata: *mut c_void)>;
pub type StreamNotifyCb = Option<unsafe extern "C" fn(s: *mut c_void, userdata: *mut c_void)>;
pub type StreamSuccessCb = Option<unsafe extern "C" fn(s: *mut c_void, success: c_int, userdata: *mut c_void)>;
pub type FreeCb = Option<unsafe extern "C" fn(p: *mut c_void)>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn layouts_match_libpulse_on_x86_64() {
        assert_eq!(size_of::<SampleSpec>(), 12);
        assert_eq!(size_of::<CVolume>(), 132);
        assert_eq!(size_of::<TimingInfo>(), 104);
        assert_eq!(offset_of!(TimingInfo, write_index), 56);
        assert_eq!(offset_of!(TimingInfo, read_index), 72);
        assert_eq!(offset_of!(SinkInputInfo, volume), 172);
        assert_eq!(size_of::<SinkInputInfo>(), 376);
        assert_eq!(size_of::<MainloopApi>(), 14 * 8);
    }
}
