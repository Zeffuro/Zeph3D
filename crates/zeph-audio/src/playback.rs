use std::path::Path;

use crate::{Engine, Error, Mode, SourceId, SourceParams};

/// One looping stream with independent source transport and device control.
/// Opening it leaves both stopped.
pub struct Playback {
    engine: Engine,
    source: SourceId,
    running: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PlaybackStats<'a> {
    pub backend: &'a str,
    pub device_frames: u64,
    pub mixed_frames: u64,
    pub realtime_allocation_attempts: u64,
}

impl Playback {
    pub fn open(mode: Mode, path: &Path, params: SourceParams) -> Result<Self, Error> {
        let mut engine = Engine::new(mode)?;
        let source = engine.load_stream(path, true, params)?;
        Ok(Self {
            engine,
            source,
            running: false,
        })
    }

    pub fn start_device(&mut self) -> Result<(), Error> {
        self.engine.start()
    }

    pub fn stop_device(&mut self) -> Result<(), Error> {
        self.engine.stop()
    }

    pub fn set_running(&mut self, running: bool) -> Result<(), Error> {
        if running != self.running {
            if running {
                self.engine.play(self.source)?;
            } else {
                self.engine.pause(self.source)?;
            }
            self.running = running;
        }
        Ok(())
    }

    pub fn update(&mut self, params: SourceParams, running: bool) -> Result<(), Error> {
        self.engine.update(self.source, params)?;
        self.set_running(running)
    }

    pub fn stats(&self) -> PlaybackStats<'_> {
        PlaybackStats {
            backend: self.engine.backend_name(),
            device_frames: self.engine.device_frames(),
            mixed_frames: self.engine.mixed_frames(),
            realtime_allocation_attempts: self.engine.realtime_allocation_attempts(),
        }
    }
}
