use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;

use super::{worker::Report, *};

fn intent(session: u64) -> Intent {
    Intent {
        clip: Arc::new(Clip {
            session,
            path: Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../projects/showcase/assets/audio/showcase-chime.wav"),
        }),
        tick: 0,
        params: SourceParams {
            position: [-2.15, 0.65, -0.75],
            gain: 0.0,
        },
        running: true,
    }
}

fn wait(worker: &Worker, done: impl Fn(&Report) -> bool) -> Report {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (report, pending) = worker.report();
        if !pending && done(&report) {
            return report;
        }
        assert!(
            Instant::now() < deadline,
            "audio worker did not settle: {:?}",
            report.error
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn play_audio_worker_pauses_callbacks_and_restarts_from_a_new_clip() -> Result<()> {
    let worker = Worker::spawn(Mode::NullDevice)?;
    let mut request = intent(1);
    worker.submit(Some(request.clone()));
    let opened = wait(&worker, |report| report.phase == Phase::Playing);
    assert!(
        opened
            .backend
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("null"))
    );
    thread::sleep(Duration::from_millis(60));

    request.running = false;
    worker.submit(Some(request.clone()));
    let paused = wait(&worker, |report| report.phase == Phase::Paused);
    assert!(paused.device_frames >= 480 && paused.mixed_frames >= 480);
    assert_eq!(paused.allocations, 0);
    thread::sleep(Duration::from_millis(40));

    for tick in 1..=120 {
        request.tick = tick;
        request.params.position[0] = tick as f32 * 0.02;
        worker.submit(Some(request.clone()));
    }
    let stepped = wait(&worker, |report| report.tick == Some(120));
    assert!(stepped.phase == Phase::Paused);
    assert_eq!(stepped.device_frames, paused.device_frames);
    assert_eq!(stepped.mixed_frames, paused.mixed_frames);
    assert_eq!(stepped.params.unwrap().position, request.params.position);

    request.running = true;
    worker.submit(Some(request.clone()));
    wait(&worker, |report| report.phase == Phase::Playing);
    thread::sleep(Duration::from_millis(60));
    request.running = false;
    worker.submit(Some(request));
    assert!(
        wait(&worker, |report| report.phase == Phase::Paused).device_frames > paused.device_frames
    );

    worker.submit(None);
    wait(&worker, |report| report.phase == Phase::Idle);
    let mut restarted = intent(2);
    restarted.running = false;
    worker.submit(Some(restarted));
    let next = wait(&worker, |report| report.phase == Phase::Paused);
    assert_eq!(next.clip.unwrap().session, 2);
    assert_eq!(next.device_frames, 0);
    Ok(())
}

#[test]
fn play_audio_worker_recovers_on_a_new_session_after_stream_open_failure() -> Result<()> {
    let worker = Worker::spawn(Mode::NullDevice)?;
    let mut missing = intent(1);
    Arc::get_mut(&mut missing.clip)
        .unwrap()
        .path
        .set_extension("missing");
    worker.submit(Some(missing));
    assert!(
        wait(&worker, |report| report.phase == Phase::Failed)
            .error
            .is_some()
    );
    worker.submit(Some(intent(2)));
    let opened = wait(&worker, |report| report.phase == Phase::Playing);
    assert_eq!(opened.clip.unwrap().session, 2);
    Ok(())
}

#[test]
fn button_sound_uses_native_callbacks_without_resuming_a_paused_stream() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let cue = directory.path().join("cue.wav");
    let frames = 4800_u32;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + 2 * frames).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data");
    bytes.extend((2 * frames).to_le_bytes());
    bytes.extend(4000_i16.to_le_bytes().repeat(frames as usize));
    std::fs::write(&cue, bytes)?;

    let worker = Worker::spawn(Mode::NullDevice)?;
    let mut stream = intent(1);
    stream.running = false;
    worker.submit(Some(stream));
    let paused = wait(&worker, |report| report.phase == Phase::Paused);
    assert_eq!(paused.device_frames, 0);
    worker.cue(cue, true);
    let mixed = wait(&worker, |report| {
        report.button_cues == 1 && report.device_frames >= 480
    });
    assert_eq!(mixed.phase.name(), "paused");
    assert_eq!(mixed.allocations, 0);
    assert!(mixed.cue_error.is_none());
    worker.retire_stream();
    let finished = wait(&worker, |report| {
        report.phase == Phase::Idle
            && !report.button_active
            && report.device_frames >= u64::from(frames)
    });
    thread::sleep(Duration::from_millis(80));
    assert_eq!(worker.report().0.device_frames, finished.device_frames);
    worker.submit(None);
    let cleared = wait(&worker, |report| report.button_cues == 0);
    assert_eq!(cleared.device_frames, 0);
    Ok(())
}
