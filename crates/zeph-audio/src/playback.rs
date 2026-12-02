use std::{collections::VecDeque, path::Path};

use crate::{Engine, Error, Mode, SourceId, SourceParams};

const MAX_CUE_VOICES: usize = 8;

pub struct Playback {
    engine: Engine,
    source: Option<SourceId>,
    cues: VecDeque<SourceId>,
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
        let mut playback = Self::empty(mode)?;
        playback.set_stream(path, params)?;
        Ok(playback)
    }

    pub fn empty(mode: Mode) -> Result<Self, Error> {
        Ok(Self {
            engine: Engine::new(mode)?,
            source: None,
            cues: VecDeque::new(),
            running: false,
        })
    }

    pub fn set_stream(&mut self, path: &Path, params: SourceParams) -> Result<(), Error> {
        self.clear_stream()?;
        self.source = Some(self.engine.load_stream(path, true, params)?);
        Ok(())
    }

    pub fn clear_stream(&mut self) -> Result<(), Error> {
        if let Some(source) = self.source.take() {
            self.engine.remove(source)?;
        }
        self.running = false;
        Ok(())
    }

    pub fn has_stream(&self) -> bool {
        self.source.is_some()
    }

    pub fn play_cue(&mut self, bytes: &[u8], gain: f32) -> Result<(), Error> {
        self.reap_cues()?;
        let source = self.engine.load_cue(bytes, gain)?;
        if self.cues.len() == MAX_CUE_VOICES {
            self.engine
                .remove(self.cues.pop_front().expect("full cue voices"))?;
        }
        if let Err(error) = self.engine.play(source) {
            self.engine.remove(source)?;
            return Err(error);
        }
        self.cues.push_back(source);
        Ok(())
    }

    pub fn set_cues_muted(&mut self, muted: bool) -> Result<(), Error> {
        for &source in &self.cues {
            self.engine
                .cue_gain(source, if muted { 0.0 } else { 1.0 })?;
        }
        Ok(())
    }

    pub fn reap_cues(&mut self) -> Result<bool, Error> {
        let mut index = 0;
        while let Some(&source) = self.cues.get(index) {
            if self.engine.cue_finished(source)? {
                self.engine.remove(source)?;
                self.cues.remove(index);
            } else {
                index += 1;
            }
        }
        Ok(!self.cues.is_empty())
    }

    pub fn mix(&mut self, pcm: &mut [f32]) -> Result<(), Error> {
        self.engine.mix(pcm)
    }

    pub fn start_device(&mut self) -> Result<(), Error> {
        self.engine.start()
    }

    pub fn stop_device(&mut self) -> Result<(), Error> {
        self.engine.stop()
    }

    pub fn set_running(&mut self, running: bool) -> Result<(), Error> {
        if let Some(source) = self.source
            && running != self.running
        {
            if running {
                self.engine.play(source)?;
            } else {
                self.engine.pause(source)?;
            }
            self.running = running;
        }
        Ok(())
    }

    pub fn update(&mut self, params: SourceParams, running: bool) -> Result<(), Error> {
        if let Some(source) = self.source {
            self.engine.update(source, params)?;
        }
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
