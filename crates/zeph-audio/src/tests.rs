use std::{
    io::Write,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_wave(path: &Path) -> std::io::Result<()> {
    let frames = 2 * SAMPLE_RATE + 960;
    let sample_bytes = frames * 2;
    let file = std::fs::File::create(path)?;
    let mut out = std::io::BufWriter::new(file);
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + sample_bytes).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&[16, 0, 0, 0, 1, 0, 1, 0])?;
    out.write_all(&SAMPLE_RATE.to_le_bytes())?;
    out.write_all(&(SAMPLE_RATE * 2).to_le_bytes())?;
    out.write_all(&[2, 0, 16, 0])?;
    out.write_all(b"data")?;
    out.write_all(&sample_bytes.to_le_bytes())?;
    for frame in 0..frames {
        let phase = (frame % 120) as f32 * std::f32::consts::TAU / 120.0;
        out.write_all(&((phase.sin() * 12_000.0) as i16).to_le_bytes())?;
    }
    out.flush()
}

fn energy(samples: &[f32]) -> [f32; CHANNELS] {
    samples
        .as_chunks::<CHANNELS>()
        .0
        .iter()
        .fold([0.0; CHANNELS], |[left, right], &[l, r]| {
            [left + l * l, right + r * r]
        })
}

fn params(x: f32) -> SourceParams {
    SourceParams {
        position: [x, 0.0, -1.0],
        gain: 0.7,
    }
}

#[test]
fn button_sound_mixes_resampled_stereo_one_shots_at_fixed_capacity() -> TestResult {
    let wave = |left: i16, right: i16| {
        let rate = 44_100_u32;
        let frames = 441_u32;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + frames * 4).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        bytes.extend(rate.to_le_bytes());
        bytes.extend((4 * rate).to_le_bytes());
        bytes.extend(b"\x04\0\x10\0data");
        bytes.extend((4 * frames).to_le_bytes());
        for _ in 0..frames {
            bytes.extend(left.to_le_bytes());
            bytes.extend(right.to_le_bytes());
        }
        bytes
    };
    let left = wave(4_000, 0);
    let right = wave(0, -6_000);
    let mut playback = Playback::empty(Mode::Offline)?;
    let mut samples = [0.0; CHANNELS * 720];
    playback.mix(&mut samples)?;
    assert_eq!(energy(&samples), [0.0; 2]);
    assert!(playback.play_cue(b"invalid", 1.0).is_err());
    playback.play_cue(&left, 1.0)?;
    playback.play_cue(&right, 1.0)?;
    playback.update(params(3.0), false)?;
    playback.mix(&mut samples)?;
    assert!(samples[200] > 0.1 && samples[201] < -0.15);
    assert_eq!(&samples[CHANNELS * 500..], &[0.0; CHANNELS * 220]);
    assert!(!playback.reap_cues()?);
    for _ in 0..40 {
        playback.play_cue(&left, 1.0)?;
    }
    playback.set_cues_muted(true)?;
    playback.mix(&mut samples)?;
    assert!(
        samples[CHANNELS * 100..]
            .iter()
            .all(|sample| *sample == 0.0)
    );
    assert!(!playback.reap_cues()?);
    assert_eq!(playback.stats().realtime_allocation_attempts, 0);
    Ok(())
}

#[test]
fn offline_stream_crosses_pages_and_loops_with_spatial_panning() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("chïme.wav");
    write_wave(&path)?;
    let mut engine = Engine::new(Mode::Offline)?;
    let source = engine.load_stream(&path, true, params(-2.0))?;
    let mut block = [0.0; 480 * CHANNELS];
    engine.mix(&mut block)?;
    assert_eq!(energy(&block), [0.0; CHANNELS]);
    engine.play(source)?;

    for block_index in 0..420 {
        if block_index == 150 {
            engine.update(source, params(2.0))?;
        }
        engine.mix(&mut block)?;
        assert!(
            block
                .iter()
                .all(|sample| sample.is_finite() && sample.abs() <= 1.0)
        );
        let [left, right] = energy(&block);
        assert!(left + right > 0.04, "silent stream block {block_index}");
        if (10..150).contains(&block_index) {
            assert!(left > 2.0 * right, "left source produced {left} vs {right}");
        }
        if block_index >= 160 {
            assert!(
                right > 2.0 * left,
                "right source produced {left} vs {right}"
            );
        }
    }
    engine.pause(source)?;
    engine.mix(&mut block)?;
    assert_eq!(energy(&block), [0.0; CHANNELS]);
    engine.play(source)?;
    engine.mix(&mut block)?;
    assert!(energy(&block)[1] > 0.04);
    assert_eq!(engine.mixed_frames(), 423 * 480);
    assert_eq!(engine.realtime_allocation_attempts(), 0);
    Ok(())
}

#[test]
fn stale_foreign_and_malformed_sources_fail_without_losing_live_handles() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("chime.wav");
    write_wave(&path)?;
    let mut engine = Engine::new(Mode::Offline)?;
    let mut other = Engine::new(Mode::Offline)?;
    assert!(
        engine
            .load_stream(&path.with_extension("missing"), false, params(0.0))
            .is_err()
    );
    assert!(matches!(
        engine.load_stream(&path, false, params(f32::NAN)),
        Err(Error::SourceParams)
    ));
    let old = engine.load_stream(&path, false, params(0.0))?;
    assert!(matches!(other.play(old), Err(Error::UnknownSource)));
    engine.remove(old)?;
    let current = engine.load_stream(&path, false, params(0.0))?;
    assert_ne!(old, current);
    assert!(matches!(engine.remove(old), Err(Error::UnknownSource)));
    engine.play(current)?;
    assert!(matches!(
        engine.mix(&mut [0.0]),
        Err(Error::InvalidMixBuffer)
    ));
    Ok(())
}

#[test]
fn null_device_runs_real_callbacks_and_stops_before_stream_release() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("chime.wav");
    write_wave(&path)?;
    let mut engine = Engine::new(Mode::NullDevice)?;
    assert_eq!(engine.mixed_frames(), 0);
    assert!(matches!(
        engine.mix(&mut [0.0; CHANNELS]),
        Err(Error::OfflineMixRequired)
    ));
    for cycle in 0..3 {
        let before = engine.mixed_frames();
        let source = engine.load_stream(&path, true, params(-2.0))?;
        engine.play(source)?;
        engine.start()?;
        let limit = Instant::now() + Duration::from_secs(2);
        while engine.mixed_frames() < before + 480 && Instant::now() < limit {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            engine.mixed_frames() >= before + 480,
            "no callback in cycle {cycle}"
        );
        engine.update(source, params(2.0))?;
        engine.pause(source)?;
        engine.remove(source)?;
        engine.stop()?;
        let stopped = engine.mixed_frames();
        thread::sleep(Duration::from_millis(30));
        assert_eq!(engine.mixed_frames(), stopped);
    }
    assert_eq!(engine.realtime_allocation_attempts(), 0);
    Ok(())
}

#[test]
fn independent_audio_engines_can_open_streams_concurrently() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("chime.wav");
    write_wave(&path)?;
    let barrier = std::sync::Barrier::new(4);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    let mut engine = Engine::new(Mode::Offline).unwrap();
                    let source = engine.load_stream(&path, true, params(0.0)).unwrap();
                    engine.play(source).unwrap();
                    let mut buffer = [0.0; 480 * CHANNELS];
                    engine.mix(&mut buffer).unwrap();
                    assert!(energy(&buffer).iter().all(|&channel| channel > 0.1));
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
    });
    Ok(())
}

#[test]
#[ignore = "requires a default physical or system audio device"]
fn default_device_opens_mixes_silence_and_closes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("silent-stream.wav");
    write_wave(&path)?;
    let mut engine = Engine::new(Mode::DefaultDevice)?;
    println!("Default audio backend: {}", engine.backend_name());
    assert_eq!(engine.device_frames(), 0);
    engine.start()?;
    let started = engine.device_frames();
    let source = engine.load_stream(
        &path,
        true,
        SourceParams {
            gain: 0.0,
            ..params(0.0)
        },
    )?;
    engine.play(source)?;
    let limit = Instant::now() + Duration::from_secs(2);
    while (engine.device_frames() < started + 480 || engine.mixed_frames() < 480)
        && Instant::now() < limit
    {
        thread::sleep(Duration::from_millis(10));
    }
    engine.stop()?;
    let stopped = engine.device_frames();
    println!("Delivered {stopped} silent device frames ({started} during startup)");
    println!(
        "Mixed {} frames from a zero-gain stream",
        engine.mixed_frames()
    );
    assert!(stopped >= started + 480);
    assert!(engine.mixed_frames() >= 480);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(engine.device_frames(), stopped);
    assert_eq!(engine.realtime_allocation_attempts(), 0);
    Ok(())
}
