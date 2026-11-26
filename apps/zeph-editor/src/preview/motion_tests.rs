use std::path::Path;

use super::*;
use zeph_rhi::{AlphaMode, TextureSlots};

mod ldr;

#[derive(Default)]
struct Target {
    textures: TextureSlots<()>,
    supports_motion: bool,
    supports_ldr_motion: bool,
    reset_ldr_continuity: bool,
    supports_hdr_motion: bool,
    reset_hdr_continuity: bool,
    supports_temporal: bool,
    temporal_samples: u8,
    releases: usize,
}

enum Draw {
    Color(Vec<[f32; 4]>),
    Motion(bool, usize),
    LdrMotion {
        attempted_continuity: bool,
        moving_vertices: usize,
        covered_vertices: usize,
        first_instance: Option<[f32; 4]>,
    },
    HdrMotion {
        attempted_continuity: bool,
        moving_vertices: Option<usize>,
        first_instance: Option<[f32; 4]>,
    },
    Temporal {
        moving_hdr_vertices: Option<usize>,
        indexed_candidates: Option<usize>,
        opaque_materials: usize,
        masks: usize,
        blends: usize,
    },
}

impl PreviewTarget for Target {
    type Output = Draw;

    fn draw(&mut self, frame: Frame<'_>) -> Result<Draw> {
        Ok(Draw::Color(
            frame
                .vertices
                .iter()
                .map(|vertex| vertex.clip_position)
                .collect(),
        ))
    }

    fn draw_motion(&mut self, vertices: &[MotionVertex], continuous: bool) -> Result<Option<Draw>> {
        let valid = vertices
            .iter()
            .filter(|vertex| vertex.history_valid != 0)
            .count();
        Ok(self
            .supports_motion
            .then_some(Draw::Motion(continuous, valid)))
    }

    fn draw_ldr_motion_debug(
        &mut self,
        frame: Frame<'_>,
        vertices: &[MotionVertex],
        continuous: bool,
    ) -> Result<Option<(Draw, bool)>> {
        if !self.supports_ldr_motion {
            return Ok(None);
        }
        assert!(frame.lighting.is_none());
        assert!(
            frame
                .vertices
                .iter()
                .map(|vertex| vertex.clip_position)
                .eq(vertices.iter().map(|vertex| vertex.current_clip))
        );
        assert!(
            frame
                .draws
                .iter()
                .any(|draw| draw.alpha.is_masked() && draw.texture.is_some())
        );
        let (covered_vertices, moving_vertices) = if frame.visibility.is_some() {
            (0, 0)
        } else {
            let blended_vertices = frame
                .draws
                .iter()
                .filter(|draw| draw.alpha == AlphaMode::Blend)
                .map(|draw| draw.vertex_count as usize)
                .sum::<usize>();
            assert!(blended_vertices > 0);
            let moving_vertices = frame
                .draws
                .iter()
                .filter(|draw| draw.alpha != AlphaMode::Blend)
                .flat_map(|draw| {
                    let start = draw.first_vertex as usize;
                    &vertices[start..start + draw.vertex_count as usize]
                })
                .filter(|vertex| {
                    vertex.history_valid != 0 && vertex.current_clip != vertex.previous_clip
                })
                .count();
            (vertices.len() - blended_vertices, moving_vertices)
        };
        let draw = Draw::LdrMotion {
            attempted_continuity: continuous,
            moving_vertices,
            covered_vertices,
            first_instance: frame
                .visibility
                .and_then(|batch| batch.instances().first())
                .map(|instance| instance.center_half_size),
        };
        let accepted = continuous && !std::mem::take(&mut self.reset_ldr_continuity);
        Ok(Some((draw, accepted)))
    }

    fn draw_hdr_motion_debug(
        &mut self,
        frame: Frame<'_>,
        motion: Option<HdrMotion<'_>>,
        continuous: bool,
    ) -> Result<Option<(Draw, bool)>> {
        if !self.supports_hdr_motion {
            return Ok(None);
        }
        let moving_vertices = motion.map(|motion| {
            assert_eq!(motion.flat.len(), frame.lighting.unwrap().vertices.len());
            assert_eq!(motion.materials.len(), frame.material_details.len());
            assert!(frame.draws.iter().any(|draw| {
                draw.alpha.is_masked() && draw.lighting_material_bindings().is_some()
            }));
            motion
                .flat
                .iter()
                .chain(motion.materials)
                .filter(|vertex| {
                    vertex.history_valid != 0 && vertex.current_clip != vertex.previous_clip
                })
                .count()
        });
        let draw = Draw::HdrMotion {
            attempted_continuity: continuous,
            moving_vertices,
            first_instance: frame
                .visibility
                .and_then(|batch| batch.instances().first())
                .map(|instance| instance.center_half_size),
        };
        let accepted = continuous && !std::mem::take(&mut self.reset_hdr_continuity);
        Ok(Some((draw, accepted)))
    }

    fn clear_motion(&mut self) {
        self.temporal_samples = 0;
        self.releases += 1;
    }

    fn draw_temporal(
        &mut self,
        frame: Frame<'_>,
        input: TemporalInput<'_>,
        continuous: bool,
    ) -> Result<Option<(Draw, u8)>> {
        let moving_hdr_vertices = match input {
            TemporalInput::Hdr(motion) => {
                assert_eq!(motion.flat.len(), frame.lighting.unwrap().vertices.len());
                assert_eq!(motion.materials.len(), frame.material_details.len());
                Some(
                    motion
                        .flat
                        .iter()
                        .chain(motion.materials)
                        .filter(|vertex| {
                            vertex.history_valid != 0 && vertex.current_clip != vertex.previous_clip
                        })
                        .count(),
                )
            }
            TemporalInput::Clip(vertices) if frame.lighting.is_some() => {
                assert!(vertices.is_empty());
                None
            }
            TemporalInput::Clip(vertices) => {
                assert!(
                    frame
                        .vertices
                        .iter()
                        .map(|vertex| vertex.clip_position)
                        .eq(vertices.iter().map(|vertex| vertex.current_clip))
                );
                None
            }
        };
        if !self.supports_temporal {
            return Ok(None);
        }
        self.temporal_samples = if continuous {
            self.temporal_samples.saturating_add(1)
        } else {
            1
        };
        let draw = Draw::Temporal {
            moving_hdr_vertices,
            indexed_candidates: frame.visibility.map(|batch| batch.instances().len()),
            opaque_materials: frame
                .draws
                .iter()
                .filter(|draw| draw.alpha == AlphaMode::Opaque && draw.texture.is_some())
                .count(),
            masks: frame
                .draws
                .iter()
                .filter(|draw| draw.alpha.is_masked())
                .count(),
            blends: frame
                .draws
                .iter()
                .filter(|draw| draw.alpha == AlphaMode::Blend)
                .count(),
        };
        Ok(Some((draw, self.temporal_samples)))
    }

    fn supports_texture_format(&self, _: TextureFormat) -> bool {
        true
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        Ok(uploads.iter().map(|_| self.textures.insert(())).collect())
    }
}

#[test]
fn graphics_preview_reseeds_temporal_history_only_when_effects_change() -> Result<()> {
    use zeph_render::settings::{SceneEffect, SettingsLayers, SettingsPatch};

    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("distance-fog"))?;
    let mut preview = ScenePreview::new(Target {
        supports_temporal: true,
        ..Default::default()
    });
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Temporal));
    preview.render(&project, index)?;
    preview.render(&project, index)?;
    assert_eq!(preview.temporal_samples(), Some(2));

    let overrides = SettingsPatch {
        fog: Some(SceneEffect::Off),
        ..Default::default()
    };
    let layers = SettingsLayers {
        project: Some(project.default_settings()),
        ..Default::default()
    };
    let settings = SettingsLayers {
        preview: Some(&overrides),
        ..layers
    }
    .effective();
    preview.set_graphics_preview(settings);
    preview.render(&project, index)?;
    assert_eq!(preview.temporal_samples(), Some(1));
    preview.set_graphics_preview(settings);
    preview.render(&project, index)?;
    assert_eq!(preview.temporal_samples(), Some(2));
    preview.set_graphics_preview(layers.effective());
    preview.render(&project, index)?;
    assert_eq!(preview.temporal_samples(), Some(1));
    Ok(())
}

#[test]
fn temporal_and_motion_modes_do_not_reuse_history() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("hierarchy"))?;
    let mut preview = ScenePreview::new(Target {
        supports_motion: true,
        ..Default::default()
    });
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Temporal));
    assert!(matches!(preview.render(&project, index)?, Draw::Color(_)));
    assert_eq!(preview.temporal_samples(), None);
    preview.target.supports_temporal = true;
    for samples in 1..=2 {
        assert!(matches!(
            preview.render(&project, index)?,
            Draw::Temporal { .. }
        ));
        assert_eq!(preview.temporal_samples(), Some(samples));
        assert!(preview.motion_report().is_none());
    }
    let tick = preview.tick();
    preview.set_motion_mode(Some(MotionMode::Vectors));
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Motion(false, 0)
    ));
    assert_eq!(preview.temporal_samples(), None);
    preview.set_motion_mode(Some(MotionMode::Temporal));
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Temporal { .. }
    ));
    assert_eq!(preview.temporal_samples(), Some(1));
    assert_eq!(preview.tick(), tick);
    Ok(())
}

#[test]
fn textured_skin_reaches_temporal_submission_with_its_material_ranges() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("textured-signal-arm"))?;
    let mut preview = ScenePreview::new(Target {
        supports_motion: true,
        supports_temporal: true,
        ..Default::default()
    });
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Temporal));
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Temporal { opaque_materials, masks, blends, .. }
            if opaque_materials > 0 && masks > 0 && blends == 2
    ));
    preview.step()?;
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Temporal { .. }
    ));
    assert_eq!(preview.temporal_samples(), Some(2));
    preview.set_motion_mode(Some(MotionMode::Vectors));
    assert!(matches!(preview.render(&project, index)?, Draw::Color(_)));
    assert!(preview.motion_report().is_none());
    Ok(())
}

#[test]
fn indexed_temporal_preview_reseeds_after_a_camera_cut() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("indexed-textured-materials"))?;
    let mut preview = ScenePreview::new(Target {
        supports_temporal: true,
        ..Default::default()
    });
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Temporal));
    for samples in 1..=2 {
        assert!(matches!(
            preview.render(&project, index)?,
            Draw::Temporal {
                indexed_candidates: Some(16_384),
                opaque_materials: 2,
                masks: 1,
                ..
            }
        ));
        assert_eq!(preview.temporal_samples(), Some(samples));
    }
    let tick = preview.tick();
    preview.reset_motion_history();
    preview.render(&project, index)?;
    assert_eq!(preview.temporal_samples(), Some(1));
    assert_eq!(preview.tick(), tick);
    preview.target.supports_temporal = false;
    assert!(matches!(preview.render(&project, index)?, Draw::Color(_)));
    assert_eq!(preview.temporal_samples(), None);
    preview.target.supports_temporal = true;
    preview.render(&project, index)?;
    assert_eq!(preview.temporal_samples(), Some(1));
    Ok(())
}

#[test]
fn hdr_temporal_preview_submits_the_lighting_material_frame() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("hdr-signal-arm"))?;
    let mut preview = ScenePreview::new(Target {
        supports_temporal: true,
        ..Default::default()
    });
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Temporal));
    for samples in 1..=2 {
        assert!(matches!(
            preview.render(&project, index)?,
            Draw::Temporal { moving_hdr_vertices: Some(0), opaque_materials, masks, .. }
                if opaque_materials > 0 && masks > 0
        ));
        assert_eq!(preview.temporal_samples(), Some(samples));
    }
    preview.step()?;
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Temporal { moving_hdr_vertices: Some(count), .. } if count > 0
    ));
    assert_eq!(preview.temporal_samples(), Some(3));
    Ok(())
}

#[test]
fn hdr_motion_preview_commits_accepted_poses_and_reports_history_resets() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let arm = project.scene_index(Some("hdr-signal-arm"))?;
    let indexed = project.scene_index(Some("moving-indexed-hdr"))?;
    let camera = project.scene_index(Some("hdr-lighting"))?;
    let mut preview = ScenePreview::new(Target {
        supports_hdr_motion: true,
        ..Default::default()
    });
    preview.set_motion_mode(Some(MotionMode::Vectors));
    preview.select(&project, arm)?;
    assert!(matches!(
        preview.render(&project, arm)?,
        Draw::HdrMotion {
            attempted_continuity: false,
            moving_vertices: Some(0),
            ..
        }
    ));
    let report = preview.motion_report().unwrap();
    assert!(!report.continuous && report.vertices > 0);
    assert_eq!(report.indexed_template_indices, None);
    preview.step()?;
    assert!(matches!(
        preview.render(&project, arm)?,
        Draw::HdrMotion { attempted_continuity: true, moving_vertices: Some(count), .. } if count > 0
    ));
    assert!(preview.motion_report().unwrap().continuous);

    preview.target.supports_hdr_motion = false;
    preview.step()?;
    assert!(matches!(preview.render(&project, arm)?, Draw::Color(_)));
    assert!(preview.motion_report().is_none());
    preview.target.supports_hdr_motion = true;
    assert!(matches!(
        preview.render(&project, arm)?,
        Draw::HdrMotion {
            attempted_continuity: false,
            moving_vertices: Some(0),
            ..
        }
    ));

    preview.select(&project, indexed)?;
    let Draw::HdrMotion {
        attempted_continuity: false,
        moving_vertices: None,
        first_instance: Some(initial),
    } = preview.render(&project, indexed)?
    else {
        anyhow::bail!("indexed HDR should seed history from instance poses");
    };
    let report = preview.motion_report().unwrap();
    assert_eq!(report.indexed_candidates, Some(16));
    assert!(
        report
            .indexed_template_indices
            .is_some_and(|count| count > 0)
    );
    preview.step()?;
    preview.target.reset_hdr_continuity = true;
    assert!(matches!(
        preview.render(&project, indexed)?,
        Draw::HdrMotion { attempted_continuity: true, first_instance: Some(current), .. }
            if current != initial
    ));
    assert!(!preview.motion_report().unwrap().continuous);
    preview.render(&project, indexed)?;
    assert!(preview.motion_report().unwrap().continuous);
    let tick = preview.tick();
    preview.reset_motion_history();
    assert!(matches!(
        preview.render(&project, indexed)?,
        Draw::HdrMotion {
            attempted_continuity: false,
            ..
        }
    ));
    assert!(!preview.motion_report().unwrap().continuous);
    assert_eq!(preview.tick(), tick);

    preview.select(&project, camera)?;
    for attempted_continuity in [false, true] {
        assert!(matches!(
            preview.render(&project, camera)?,
            Draw::HdrMotion { attempted_continuity: actual, moving_vertices: None, first_instance: None }
                if actual == attempted_continuity
        ));
        assert_eq!(
            preview.motion_report().unwrap().continuous,
            attempted_continuity
        );
    }
    Ok(())
}

#[test]
fn rejected_motion_draw_falls_back_to_the_current_pose_and_reseeds() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("hierarchy"))?;
    let mut baseline = ScenePreview::new(Target::default());
    let mut preview = ScenePreview::new(Target::default());
    baseline.select(&project, index)?;
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Vectors));
    for _ in 0..2 {
        baseline.step()?;
        preview.step()?;
        let (Draw::Color(actual), Draw::Color(expected)) = (
            preview.render(&project, index)?,
            baseline.render(&project, index)?,
        ) else {
            anyhow::bail!("the unsupported target must produce the normal color frame");
        };
        assert_eq!(actual, expected);
        assert!(preview.motion_report().is_none());
    }
    preview.target.supports_motion = true;
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Motion(false, 0)
    ));
    preview.step()?;
    assert!(matches!(preview.render(&project, index)?, Draw::Motion(true, valid) if valid > 0));
    preview.reset_motion_history();
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::Motion(false, 0)
    ));
    preview.set_motion_mode(None);
    assert_eq!(preview.target.releases, 1);
    assert!(matches!(preview.render(&project, index)?, Draw::Color(_)));
    Ok(())
}
