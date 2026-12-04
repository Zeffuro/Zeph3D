use std::{path::Path, time::Duration};

use anyhow::{Result, ensure};
use zeph_render::{
    Project, SceneRenderer,
    action_replay::{MenuViewport, Recorder, RuntimeInput},
};
use zeph_rhi::Extent;

use crate::{
    capture::{CANVAS, fixed_time},
    input::LiveInput,
    replay::save_recording,
};

pub(super) struct LiveRecording {
    recorder: Recorder,
    ticks: u64,
    sealed: bool,
}

impl LiveRecording {
    pub(super) fn new(
        project: &Project,
        scene: &mut SceneRenderer,
        index: usize,
        path: &Path,
    ) -> Result<Self> {
        ensure!(
            scene.supports_action_replay(project),
            "select a scene that supports replay"
        );
        ensure!(
            !path.try_exists()?,
            "action recording destination already exists: {}",
            path.display()
        );
        if let Some(menu) = scene.menu_mut() {
            menu.layout([CANVAS.width as f32, CANVAS.height as f32], [0.0; 4])?;
            menu.record_input();
        }
        let recorder = Recorder::live(project, scene, index)?;
        Ok(Self {
            recorder,
            ticks: 0,
            sealed: false,
        })
    }

    pub(super) fn advance(
        &mut self,
        input: &mut LiveInput,
        scene: &mut SceneRenderer,
        elapsed: Duration,
        skip: bool,
    ) -> Result<Duration> {
        for _ in 0..input.recording_steps(elapsed, skip) {
            let frame = input.next_frame();
            scene.apply_action_input(&frame)?;
            self.ticks += 1;
            scene.advance_simulation(fixed_time(self.ticks))?;
            if !self.sealed {
                let result = self.recorder.live_scene_step(frame, scene);
                self.seal_at_limit(result);
            }
        }
        Ok(fixed_time(self.ticks))
    }

    pub(super) fn collect_menu(&mut self, scene: &mut SceneRenderer, extent: Extent, scale: f32) {
        let Some(menu) = scene.menu_mut() else { return };
        let viewport = extent.has_area().then_some(MenuViewport {
            size: [extent.width, extent.height],
            pixel_scale: scale,
        });
        for input in menu.drain_recorded_input() {
            self.event(RuntimeInput::Menu { input, viewport });
        }
    }

    pub(super) fn event(&mut self, input: RuntimeInput) {
        if !self.sealed {
            let result = self.recorder.live_event(input);
            self.seal_at_limit(result);
        }
    }

    fn seal_at_limit(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.sealed = true;
            eprintln!("{error}. The recorded portion will be saved when the window closes.");
        }
    }

    pub(super) fn finish(self, path: &Path) -> Result<()> {
        let recording = self.recorder.finish();
        save_recording(&recording, path)?;
        println!(
            "Saved {} recorded ticks to {}",
            recording.ticks,
            path.display()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{KeyCode, PhysicalKey};
    use zeph_render::action_replay::Recording;

    #[test]
    fn recording_replays_only_simulated_ticks_after_stalls_and_pause() -> Result<()> {
        let project = Project::read_manifest(
            br#"{"version":1,"title":"Recording","default_scene":"input","scenes":[
                {"id":"input","title":"Input","background":[0,0,0],
                "geometry":{"type":"input_workshop"}}
            ]}"#
            .as_slice(),
        )?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut input = LiveInput::new(project.input_map(), false)?;
        let workspace = tempfile::tempdir()?;
        let path = workspace.path().join("live.json");
        let mut record = LiveRecording::new(&project, &mut scene, 0, &path)?;
        input.set_active(true, Duration::ZERO);
        input.key(PhysicalKey::Code(KeyCode::KeyD), true)?;
        let state = |scene: &SceneRenderer| scene.input_position().unwrap();
        assert_eq!(
            record.advance(&mut input, &mut scene, fixed_time(30), false)?,
            fixed_time(4)
        );
        assert!((state(&scene)[0] - 0.18).abs() < 1e-6);
        input.key(PhysicalKey::Code(KeyCode::KeyD), false)?;
        assert_eq!(
            record.advance(&mut input, &mut scene, fixed_time(90), true)?,
            fixed_time(4)
        );
        assert_eq!(
            record.advance(&mut input, &mut scene, fixed_time(92), false)?,
            fixed_time(6)
        );
        input.set_scene_active(&mut scene, false, fixed_time(92));
        assert_eq!(
            record.advance(&mut input, &mut scene, fixed_time(93), false)?,
            fixed_time(7)
        );
        record.finish(&path)?;
        let bytes = std::fs::read(&path)?;
        let normalized: serde_json::Value = serde_json::from_slice(&bytes)?;
        let frame = normalized["frames"].as_array().unwrap().last().unwrap();
        assert_eq!(frame["tick"], 6);
        assert_eq!(frame["input"]["context"], "menu");
        let tape = Recording::parse(&bytes)?;
        assert_eq!(tape.ticks, 7);
        let mut playback = SceneRenderer::new(&project, 0)?;
        tape.run(&project, 0, &mut playback, [960.0, 600.0])?;
        assert_eq!(state(&scene), state(&playback));
        assert!(LiveRecording::new(&project, &mut playback, 0, &path).is_err());
        Ok(())
    }
}
