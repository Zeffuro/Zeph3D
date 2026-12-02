use std::{
    collections::BTreeSet,
    io::{BufWriter, Write},
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use zeph_audio::{CHANNELS, Engine, Mode, Playback, SAMPLE_RATE, SourceId, SourceParams};
use zeph_render::{Project, Scene, SceneAudio, SceneRenderer};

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
    if let Some(audio) = scene.audio() {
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
    }
    let cues: BTreeSet<_> = scene
        .runtime_ui_id()
        .and_then(|id| project.runtime_ui(id))
        .into_iter()
        .flat_map(zeph_ui::Document::button_sound_ids)
        .collect();
    if cues.is_empty() {
        return Ok(());
    }
    let mut playback = Playback::empty(Mode::Offline)?;
    let mut samples = [0.0; BLOCK_SAMPLES];
    for id in cues {
        let path = project
            .button_sound_path(id)
            .with_context(|| format!("missing button sound {id}"))?;
        let bytes = zeph_asset::read_cue_wave(path)?;
        playback
            .play_cue(&bytes, 1.0)
            .with_context(|| format!("decode button sound {id}"))?;
        playback.mix(&mut samples)?;
        ensure!(
            samples.iter().all(|v| v.is_finite()),
            "button sound {id} returned invalid samples"
        );
    }
    ensure!(
        playback.stats().realtime_allocation_attempts == 0,
        "button sound mixer attempted allocation on the audio thread"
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
        let result = if let Some(audio) = scene.audio() {
            match self {
                Self::Idle => open_playback(project, audio).map(|playback| {
                    *self = Self::Active(Box::new(playback));
                }),
                Self::Active(playback) => stream_path(project, audio).and_then(|path| {
                    playback.set_stream(path, params(audio, 0.0))?;
                    playback.start_device()?;
                    Ok(())
                }),
                Self::Disabled => Ok(()),
            }
        } else if let Self::Active(playback) = self {
            playback.clear_stream().map_err(Into::into)
        } else {
            Ok(())
        };
        if let Err(error) = result {
            if let Self::Active(playback) = self {
                let _ = playback.clear_stream();
            }
            eprintln!("Zeph3D scene audio unavailable: {error:#}");
        }
        self.settle_cues();
    }

    pub fn button_sounds(&mut self, project: &Project, renderer: &mut SceneRenderer) -> bool {
        let Some(menu) = renderer.menu_mut() else {
            return false;
        };
        let mut played = false;
        for id in menu.drain_button_sounds() {
            if matches!(self, Self::Disabled) {
                break;
            }
            match self.button_sound(project, &id) {
                Ok(started) => played |= started,
                Err(error) => eprintln!("Zeph3D button sound {id}: {error:#}"),
            }
        }
        played
    }

    fn button_sound(&mut self, project: &Project, id: &zeph_asset::AssetId) -> Result<bool> {
        let path = project
            .button_sound_path(id)
            .with_context(|| format!("missing button sound {id}"))?;
        let bytes = zeph_asset::read_cue_wave(path)?;
        if matches!(self, Self::Idle) {
            let playback = match Playback::empty(Mode::DefaultDevice) {
                Ok(playback) => playback,
                Err(error) => {
                    self.disable(error.into());
                    return Ok(false);
                }
            };
            *self = Self::Active(Box::new(playback));
        }
        if let Self::Active(playback) = self {
            playback.play_cue(&bytes, 1.0)?;
            if let Err(error) = playback.start_device() {
                self.disable(error.into());
                return Ok(false);
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub fn settle_cues(&mut self) -> bool {
        let Self::Active(playback) = self else {
            return false;
        };
        match playback.reap_cues() {
            Ok(true) => true,
            Ok(false) => {
                if !playback.has_stream() {
                    self.clear();
                }
                false
            }
            Err(error) => {
                eprintln!("Zeph3D button sound: {error}");
                false
            }
        }
    }

    pub fn update(&mut self, scene: &Scene, elapsed: Duration, running: bool) {
        if let (Self::Active(playback), Some(audio)) = (&mut *self, scene.audio())
            && let Err(error) = playback.update(params(audio, elapsed.as_secs_f32()), running)
        {
            self.disable(error.into());
        }
    }

    pub fn pause(&mut self) {
        if let Self::Active(playback) = self
            && let Err(error) = playback.set_running(false)
        {
            self.disable(error.into());
        }
    }

    pub fn clear(&mut self) {
        if let Self::Active(playback) = self {
            match playback.stop_device() {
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

fn open_playback(project: &Project, audio: &SceneAudio) -> Result<Playback> {
    let asset = audio.asset();
    let path = stream_path(project, audio)?;
    let mut playback =
        Playback::open(Mode::DefaultDevice, path, params(audio, 0.0)).with_context(|| {
            format!(
                "open audio asset {asset} from {} on default output device",
                path.display()
            )
        })?;
    playback
        .start_device()
        .context("start default output device")?;
    Ok(playback)
}

fn stream_path<'a>(project: &'a Project, audio: &SceneAudio) -> Result<&'a Path> {
    let asset = audio.asset();
    project
        .audio_path(asset)
        .with_context(|| format!("missing audio asset {asset}"))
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
