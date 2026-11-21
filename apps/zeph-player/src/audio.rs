use std::{
    io::{BufWriter, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use zeph_audio::{CHANNELS, Engine, Mode, SAMPLE_RATE, SourceId, SourceParams};
use zeph_render::{Project, Scene, SceneAudio};

use crate::capture::parent;

const CAPTURE_SECONDS: u32 = 3;
const BLOCK_FRAMES: usize = 240;
const BLOCK_SAMPLES: usize = BLOCK_FRAMES * CHANNELS;

fn params(audio: &SceneAudio, seconds: f32) -> SourceParams {
    SourceParams {
        position: audio.position(seconds),
        gain: audio.gain(),
    }
}

fn load_stream(engine: &mut Engine, project: &Project, audio: &SceneAudio) -> Result<SourceId> {
    let asset = audio.asset();
    let path = project
        .audio_path(asset)
        .with_context(|| format!("missing audio asset {asset}"))?;
    engine
        .load_stream(path, true, params(audio, 0.0))
        .with_context(|| format!("load audio asset {asset} from {}", path.display()))
}

fn offline_mix(project: &Project, audio: &SceneAudio) -> Result<(Engine, SourceId)> {
    let mut engine = Engine::new(Mode::Offline)?;
    let source = load_stream(&mut engine, project, audio)?;
    engine.play(source)?;
    Ok((engine, source))
}

pub(super) fn check(project: &Project, scene: &Scene) -> Result<()> {
    let Some(audio) = scene.audio() else {
        return Ok(());
    };
    let (mut engine, _) = offline_mix(project, audio)?;
    let mut samples = [0.0; BLOCK_SAMPLES];
    engine.mix(&mut samples)?;
    ensure!(
        engine.mixed_frames() == BLOCK_FRAMES as u64 && samples.iter().all(|v| v.is_finite()),
        "audio mixer returned invalid samples"
    );
    ensure!(
        engine.realtime_allocation_attempts() == 0,
        "audio mixer attempted allocation on the audio thread"
    );
    Ok(())
}

pub(super) fn capture(project: &Project, scene: &Scene, path: &Path) -> Result<()> {
    ensure!(
        !path.try_exists()?,
        "capture already exists at {}",
        path.display()
    );
    let audio = scene
        .audio()
        .with_context(|| format!("scene {} has no audio source", scene.id))?;
    let (mut engine, source) = offline_mix(project, audio)?;
    let mut file = tempfile::NamedTempFile::new_in(parent(path))?;
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        let frame_count = CAPTURE_SECONDS * SAMPLE_RATE;
        wav_header(&mut writer, frame_count)?;
        let mut samples = [0.0; BLOCK_SAMPLES];
        let mut bytes = [0; 2 * BLOCK_SAMPLES];
        for frame in (0..frame_count).step_by(BLOCK_FRAMES) {
            let frames = (frame_count - frame).min(BLOCK_FRAMES as u32) as usize;
            let seconds = frame as f32 / SAMPLE_RATE as f32;
            engine.update(source, params(audio, seconds))?;
            let samples = &mut samples[..frames * CHANNELS];
            engine.mix(samples)?;
            let bytes = &mut bytes[..samples.len() * 2];
            let (output_samples, _) = bytes.as_chunks_mut::<2>();
            for (sample, output) in samples.iter().zip(output_samples) {
                let pcm = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
                *output = pcm.to_le_bytes();
            }
            writer.write_all(bytes)?;
        }
        writer.flush()?;
    }
    file.persist_noclobber(path)?;
    println!("{} ({CAPTURE_SECONDS} s) -> {}", scene.id, path.display());
    Ok(())
}

fn wav_header(writer: &mut impl Write, frames: u32) -> std::io::Result<()> {
    let block_align = (CHANNELS * 2) as u16;
    let data_size = frames * u32::from(block_align);
    writer.write_all(b"RIFF")?;
    writer.write_all(&(36 + data_size).to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16_u32.to_le_bytes())?;
    writer.write_all(&1_u16.to_le_bytes())?;
    writer.write_all(&(CHANNELS as u16).to_le_bytes())?;
    writer.write_all(&SAMPLE_RATE.to_le_bytes())?;
    writer.write_all(&(SAMPLE_RATE * u32::from(block_align)).to_le_bytes())?;
    writer.write_all(&block_align.to_le_bytes())?;
    writer.write_all(&16_u16.to_le_bytes())?;
    writer.write_all(b"data")?;
    writer.write_all(&data_size.to_le_bytes())
}

pub(super) enum LiveAudio {
    Disabled,
    Idle,
    Active(Box<Playback>),
}

impl LiveAudio {
    pub fn select(&mut self, project: &Project, scene: &Scene) {
        self.clear();
        if matches!(self, Self::Idle)
            && let Some(audio) = scene.audio()
        {
            match Playback::new(project, audio) {
                Ok(playback) => *self = Self::Active(Box::new(playback)),
                Err(error) => self.disable(error),
            }
        }
    }

    pub fn update(&mut self, scene: &Scene, elapsed: Duration, running: bool) {
        if let (Self::Active(playback), Some(audio)) = (&mut *self, scene.audio()) {
            let result = playback
                .engine
                .update(playback.source, params(audio, elapsed.as_secs_f32()))
                .map_err(anyhow::Error::from)
                .and_then(|()| playback.set_running(running));
            if let Err(error) = result {
                self.disable(error);
            }
        }
    }

    pub fn pause(&mut self) {
        if let Self::Active(playback) = self
            && let Err(error) = playback.set_running(false)
        {
            self.disable(error);
        }
    }

    pub fn clear(&mut self) {
        if let Self::Active(playback) = self {
            match playback.engine.stop() {
                Ok(()) => *self = Self::Idle,
                Err(error) => self.disable(error.into()),
            }
        }
    }

    fn disable(&mut self, error: anyhow::Error) {
        eprintln!("Zeph3D audio disabled: {error:#}");
        *self = Self::Disabled;
    }
}

pub(super) struct Playback {
    engine: Engine,
    source: SourceId,
    running: bool,
}

impl Playback {
    fn new(project: &Project, audio: &SceneAudio) -> Result<Self> {
        let mut engine = Engine::new(Mode::DefaultDevice).context("open default output device")?;
        let source = load_stream(&mut engine, project, audio)?;
        engine.start().context("start default output device")?;
        Ok(Self {
            engine,
            source,
            running: false,
        })
    }

    fn set_running(&mut self, running: bool) -> Result<()> {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn showcase_wav_pans_and_capture_never_overwrites() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let scene = &project.scenes[project.scene_index(Some("spatial-audio"))?];
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("pan.wav");
        capture(&project, scene, &path)?;
        let wav = std::fs::read(&path)?;
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[4..8], &((wav.len() - 8) as u32).to_le_bytes());
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[22..24], &2_u16.to_le_bytes());
        assert_eq!(&wav[24..28], &48_000_u32.to_le_bytes());
        assert_eq!(&wav[34..36], &16_u16.to_le_bytes());
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(&wav[40..44], &((wav.len() - 44) as u32).to_le_bytes());
        assert_eq!(wav.len(), 44 + 3 * 48_000 * 4);
        let channel_energy = |start_ms: usize, length_ms: usize| {
            let frame = start_ms * 48;
            let frames = length_ms * 48;
            let offset = 44 + frame * 4;
            let (stereo, _) = wav[offset..offset + frames * 4].as_chunks::<4>();
            stereo.iter().fold([0_i64, 0], |[left, right], frame| {
                let l = i64::from(i16::from_le_bytes([frame[0], frame[1]]));
                let r = i64::from(i16::from_le_bytes([frame[2], frame[3]]));
                [left + l * l, right + r * r]
            })
        };
        let [left, right] = channel_energy(100, 500);
        assert!(left > 2 * right && left > 0, "{left} {right}");
        let [left, right] = channel_energy(1800, 500);
        assert!(right > 2 * left && right > 0, "{left} {right}");
        assert!(capture(&project, scene, &path).is_err());
        assert_eq!(std::fs::read(path)?, wav);
        Ok(())
    }
}
