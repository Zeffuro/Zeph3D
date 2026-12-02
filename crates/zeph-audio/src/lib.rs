mod ffi;
mod playback;

use std::{
    ffi::CStr,
    fmt,
    path::Path,
    ptr::{self, NonNull},
    sync::atomic::{AtomicU64, Ordering},
};

use ffi::*;
pub use playback::{Playback, PlaybackStats};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
const MAX_SOURCES: usize = 32;
static NEXT_ENGINE: AtomicU64 = AtomicU64::new(1);

#[repr(i32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Offline,
    DefaultDevice,
    NullDevice,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceId {
    engine: u64,
    generation: u64,
    slot: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct SourceParams {
    pub position: [f32; 3],
    pub gain: f32,
}

impl SourceParams {
    fn validate(self) -> Result<(), Error> {
        if self
            .position
            .iter()
            .all(|value| (-10_000.0..=10_000.0).contains(value))
            && (0.0..=1.0).contains(&self.gain)
        {
            Ok(())
        } else {
            Err(Error::SourceParams)
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Native { operation: &'static str, code: i32 },
    SourceCapacity,
    UnknownSource,
    SourceParams,
    InvalidPath,
    InvalidMixBuffer,
    OfflineMixRequired,
    HandleLimit,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native { operation, code } => write!(out, "{operation} failed ({code})"),
            Self::SourceCapacity => write!(out, "audio engine has {MAX_SOURCES} active sources"),
            Self::UnknownSource => write!(out, "unknown or expired audio source"),
            Self::SourceParams => write!(out, "expected a finite position and gain from 0 to 1"),
            Self::InvalidPath => write!(out, "audio path contains a null character"),
            Self::InvalidMixBuffer => write!(out, "expected a packed stereo mix buffer"),
            Self::OfflineMixRequired => write!(out, "mixing into a buffer requires offline audio"),
            Self::HandleLimit => write!(out, "audio handle identifiers exhausted"),
        }
    }
}

impl std::error::Error for Error {}

struct Source {
    generation: u64,
    native: NonNull<NativeSound>,
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe { zeph_audio_remove(self.native.as_ptr()) };
    }
}

pub struct Engine {
    id: u64,
    generation: u64,
    native: NonNull<NativeEngine>,
    sources: [Option<Source>; MAX_SOURCES],
    mode: Mode,
    running: bool,
}

impl Engine {
    pub fn new(mode: Mode) -> Result<Self, Error> {
        let id = NEXT_ENGINE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| Error::HandleLimit)?;
        let mut native = ptr::null_mut();
        native_result(
            unsafe { zeph_audio_create(mode as i32, &mut native) },
            "initialize audio engine",
        )?;
        Ok(Self {
            id,
            generation: 0,
            native: NonNull::new(native)
                .expect("successful audio initialization returned no engine"),
            sources: std::array::from_fn(|_| None),
            mode,
            running: false,
        })
    }

    pub fn backend_name(&self) -> &str {
        let name = unsafe { CStr::from_ptr(zeph_audio_backend(self.native.as_ptr())) };
        name.to_str().expect("miniaudio backend names use ASCII")
    }

    pub fn start(&mut self) -> Result<(), Error> {
        if !self.running {
            native_result(
                unsafe { zeph_audio_start(self.native.as_ptr()) },
                "start audio device",
            )?;
            self.running = true;
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        if self.running {
            native_result(
                unsafe { zeph_audio_stop(self.native.as_ptr()) },
                "stop audio device",
            )?;
            self.running = false;
        }
        Ok(())
    }

    pub fn load_stream(
        &mut self,
        path: &Path,
        looping: bool,
        params: SourceParams,
    ) -> Result<SourceId, Error> {
        params.validate()?;
        let path = native_path(path)?;
        self.add_source("open audio stream", |engine, native| unsafe {
            zeph_audio_stream(
                engine,
                path.as_ptr(),
                i32::from(looping),
                params.position.as_ptr(),
                params.gain,
                native,
            )
        })
    }

    fn load_cue(&mut self, bytes: &[u8], gain: f32) -> Result<SourceId, Error> {
        SourceParams {
            position: [0.0; 3],
            gain,
        }
        .validate()?;
        self.add_source("decode button sound", |engine, native| unsafe {
            zeph_audio_cue(engine, bytes.as_ptr(), bytes.len(), gain, native)
        })
    }

    fn add_source(
        &mut self,
        operation: &'static str,
        initialize: impl FnOnce(*mut NativeEngine, *mut *mut NativeSound) -> i32,
    ) -> Result<SourceId, Error> {
        let slot = self
            .sources
            .iter()
            .position(Option::is_none)
            .ok_or(Error::SourceCapacity)?;
        let generation = self.generation.checked_add(1).ok_or(Error::HandleLimit)?;
        let mut native = ptr::null_mut();
        native_result(initialize(self.native.as_ptr(), &mut native), operation)?;
        self.generation = generation;
        self.sources[slot] = Some(Source {
            generation,
            native: NonNull::new(native)
                .expect("successful stream initialization returned no sound"),
        });
        Ok(SourceId {
            engine: self.id,
            generation,
            slot,
        })
    }

    fn cue_finished(&self, id: SourceId) -> Result<bool, Error> {
        let sound = self.source(id)?;
        Ok(unsafe { zeph_audio_cue_finished(sound.as_ptr()) != 0 })
    }

    fn cue_gain(&self, id: SourceId, gain: f32) -> Result<(), Error> {
        let sound = self.source(id)?;
        unsafe { zeph_audio_gain(sound.as_ptr(), gain) };
        Ok(())
    }

    pub fn play(&mut self, id: SourceId) -> Result<(), Error> {
        let sound = self.source(id)?;
        native_result(
            unsafe { zeph_audio_play(sound.as_ptr()) },
            "play audio stream",
        )
    }

    pub fn pause(&mut self, id: SourceId) -> Result<(), Error> {
        let sound = self.source(id)?;
        native_result(
            unsafe { zeph_audio_pause(sound.as_ptr()) },
            "pause audio stream",
        )
    }

    pub fn update(&mut self, id: SourceId, params: SourceParams) -> Result<(), Error> {
        params.validate()?;
        let sound = self.source(id)?;
        unsafe { zeph_audio_position(sound.as_ptr(), params.position.as_ptr(), params.gain) };
        Ok(())
    }

    pub fn remove(&mut self, id: SourceId) -> Result<(), Error> {
        self.source(id)?;
        self.sources[id.slot] = None;
        Ok(())
    }

    pub fn mix(&mut self, pcm: &mut [f32]) -> Result<(), Error> {
        if self.mode != Mode::Offline {
            return Err(Error::OfflineMixRequired);
        }
        if !pcm.len().is_multiple_of(CHANNELS) {
            return Err(Error::InvalidMixBuffer);
        }
        let frames = u32::try_from(pcm.len() / CHANNELS).map_err(|_| Error::InvalidMixBuffer)?;
        native_result(
            unsafe { zeph_audio_mix(self.native.as_ptr(), pcm.as_mut_ptr(), frames) },
            "mix audio stream",
        )
    }

    pub fn realtime_allocation_attempts(&self) -> u64 {
        unsafe { zeph_audio_rt_allocations(self.native.as_ptr()) }
    }

    pub fn mixed_frames(&self) -> u64 {
        unsafe { zeph_audio_mixed_frames(self.native.as_ptr()) }
    }

    pub fn device_frames(&self) -> u64 {
        unsafe { zeph_audio_device_frames(self.native.as_ptr()) }
    }

    fn source(&self, id: SourceId) -> Result<NonNull<NativeSound>, Error> {
        self.sources
            .get(id.slot)
            .and_then(Option::as_ref)
            .filter(|source| self.id == id.engine && source.generation == id.generation)
            .map(|source| source.native)
            .ok_or(Error::UnknownSource)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.stop();
        for source in &mut self.sources {
            *source = None;
        }
        unsafe { zeph_audio_destroy(self.native.as_ptr()) };
    }
}

fn native_result(code: i32, operation: &'static str) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Native { operation, code })
    }
}

fn native_path(path: &Path) -> Result<Vec<PathChar>, Error> {
    #[cfg(windows)]
    let mut encoded: Vec<_> = {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect()
    };
    #[cfg(unix)]
    let mut encoded: Vec<_> = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str()
            .as_bytes()
            .iter()
            .map(|&b| b as PathChar)
            .collect()
    };
    if encoded.contains(&0) {
        return Err(Error::InvalidPath);
    }
    encoded.push(0);
    Ok(encoded)
}

#[cfg(test)]
mod tests;
