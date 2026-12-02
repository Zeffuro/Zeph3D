use std::ffi::{c_char, c_int};

#[cfg(windows)]
pub(super) type PathChar = u16;
#[cfg(unix)]
pub(super) type PathChar = c_char;

#[repr(C)]
pub(super) struct NativeEngine {
    _private: [u8; 0],
}

#[repr(C)]
pub(super) struct NativeSound {
    _private: [u8; 0],
}

unsafe extern "C" {
    pub(super) fn zeph_audio_create(mode: c_int, out: *mut *mut NativeEngine) -> c_int;
    pub(super) fn zeph_audio_destroy(engine: *mut NativeEngine);
    pub(super) fn zeph_audio_backend(engine: *mut NativeEngine) -> *const c_char;
    pub(super) fn zeph_audio_start(engine: *mut NativeEngine) -> c_int;
    pub(super) fn zeph_audio_stop(engine: *mut NativeEngine) -> c_int;
    pub(super) fn zeph_audio_mix(engine: *mut NativeEngine, output: *mut f32, frames: u32)
    -> c_int;
    pub(super) fn zeph_audio_rt_allocations(engine: *mut NativeEngine) -> u64;
    pub(super) fn zeph_audio_mixed_frames(engine: *mut NativeEngine) -> u64;
    pub(super) fn zeph_audio_device_frames(engine: *mut NativeEngine) -> u64;
    pub(super) fn zeph_audio_stream(
        engine: *mut NativeEngine,
        path: *const PathChar,
        looping: c_int,
        position: *const f32,
        gain: f32,
        out: *mut *mut NativeSound,
    ) -> c_int;
    pub(super) fn zeph_audio_remove(sound: *mut NativeSound);
    pub(super) fn zeph_audio_cue(
        engine: *mut NativeEngine,
        bytes: *const u8,
        size: usize,
        gain: f32,
        out: *mut *mut NativeSound,
    ) -> c_int;
    pub(super) fn zeph_audio_cue_finished(sound: *mut NativeSound) -> c_int;
    pub(super) fn zeph_audio_gain(sound: *mut NativeSound, gain: f32);
    pub(super) fn zeph_audio_play(sound: *mut NativeSound) -> c_int;
    pub(super) fn zeph_audio_pause(sound: *mut NativeSound) -> c_int;
    pub(super) fn zeph_audio_position(sound: *mut NativeSound, position: *const f32, gain: f32);
}
