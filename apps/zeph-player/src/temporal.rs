use std::time::Duration;

use anyhow::Result;
use zeph_render::{
    EditorCamera, MotionFrame, MotionHistory, Project, SceneRenderer, SceneTextureCache,
};
use zeph_rhi::{AntiAliasing, Extent, Frame, TemporalInput};

#[derive(Default)]
pub(super) struct History {
    pose: MotionHistory,
    samples: Option<u8>,
    extent: Option<Extent>,
    respawns: Option<u64>,
}

pub(super) struct Sample<'a> {
    pub extent: Extent,
    pub time: Duration,
    pub fixed_pose: bool,
    pub camera: Option<&'a EditorCamera>,
}

impl History {
    pub fn new(mode: AntiAliasing) -> Option<Self> {
        (mode == AntiAliasing::Taa).then(Self::default)
    }

    pub fn samples(&self) -> Option<u8> {
        self.samples
    }

    pub fn invalidate(&mut self) {
        self.pose.invalidate();
        self.samples = None;
    }

    pub fn draw<T>(
        &mut self,
        scene: &mut SceneRenderer,
        project: &Project,
        textures: &SceneTextureCache,
        sample: Sample<'_>,
        submit: impl FnOnce(Frame<'_>, Option<TemporalInput<'_>>, bool) -> Result<(T, Option<u8>)>,
    ) -> Result<T> {
        let respawns = scene.character_respawns();
        if self.extent.replace(sample.extent) != Some(sample.extent) || self.respawns != respawns {
            self.invalidate();
        }
        let sprite = project.scenes[scene.scene_index()].texture_id();
        let (frame, motion) = if sample.fixed_pose {
            scene.frame_at_current_pose_with_motion(
                project,
                sample.extent,
                sample.time,
                sample.camera,
                &mut self.pose,
            )?
        } else {
            scene.frame_with_motion(project, sample.extent, sample.time, &mut self.pose)?
        };
        let result = frame.with_textures(textures, sprite, |frame| {
            let (input, continuous) = input(frame, motion.as_ref(), self.samples.is_some());
            submit(frame, input, continuous)
        });
        self.samples = result.as_ref().ok().and_then(|(_, samples)| *samples);
        self.respawns = respawns;
        if self.samples.is_some() && motion.is_some() {
            self.pose.commit();
        } else {
            self.pose.invalidate();
        }
        result.map(|(output, _)| output)
    }
}

fn input<'a>(
    frame: Frame<'_>,
    motion: Option<&MotionFrame<'a>>,
    previous_temporal: bool,
) -> (Option<TemporalInput<'a>>, bool) {
    if let Some((hdr, continuous)) =
        motion.and_then(|motion| motion.hdr.map(|hdr| (hdr, motion.continuous)))
    {
        (Some(TemporalInput::Hdr(hdr)), continuous)
    } else if frame.visibility.is_some() || frame.lighting.is_some() {
        (Some(TemporalInput::Clip(&[])), previous_temporal)
    } else if let Some(motion) = motion {
        (
            Some(TemporalInput::Clip(motion.vertices)),
            motion.continuous,
        )
    } else {
        (None, false)
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;

    #[test]
    fn a_skipped_draw_and_a_resize_reseed_the_player_history() -> Result<()> {
        let project = Project::read_manifest(
            include_bytes!("../../../projects/showcase/project.json").as_slice(),
        )?;
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some("hierarchy"))?)?;
        let textures = SceneTextureCache::default();
        let mut history = History::new(AntiAliasing::Taa).unwrap();
        let size = Extent {
            width: 960,
            height: 600,
        };
        for (extent, attempt, continuous, samples) in [
            (size, 0, false, Some(1)),
            (size, 1, true, Some(2)),
            (size, 2, true, None),
            (size, 3, false, Some(1)),
            (Extent { width: 800, ..size }, 4, false, Some(1)),
        ] {
            history.draw(
                &mut scene,
                &project,
                &textures,
                Sample {
                    extent,
                    time: Duration::from_millis(attempt * 17),
                    fixed_pose: false,
                    camera: None,
                },
                |_, input, can_reuse| {
                    let TemporalInput::Clip(vertices) =
                        input.context("expected hierarchy motion")?
                    else {
                        anyhow::bail!("expected clip-space motion");
                    };
                    assert_eq!(continuous, can_reuse);
                    assert!(!vertices.is_empty());
                    assert!(
                        vertices
                            .iter()
                            .all(|vertex| { vertex.history_valid == u32::from(continuous) })
                    );
                    Ok(((), samples))
                },
            )?;
            assert_eq!(history.samples(), samples);
        }
        Ok(())
    }
}
