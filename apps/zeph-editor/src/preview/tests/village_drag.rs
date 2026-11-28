use std::{path::PathBuf, time::Instant};

use serde_json::{Value, json};

use super::*;

const SCENE: &str = "village-static";
const PROP: &str = "node-0455";
const SAMPLES: usize = 12;

#[derive(Default)]
struct Measurements {
    edit: Vec<f64>,
    preparation: Vec<f64>,
    draw: Vec<f64>,
    wgpu_prepare: Vec<f64>,
    gpu_lighting: Vec<f64>,
    total: Vec<f64>,
}

impl Measurements {
    fn summary(&mut self) -> Value {
        fn percentiles(samples: &mut [f64]) -> Value {
            if samples.is_empty() {
                return Value::Null;
            }
            samples.sort_unstable_by(f64::total_cmp);
            let rank = |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1];
            json!({"p50": rank(50), "p95": rank(95)})
        }
        json!({
            "samples": self.total.len(),
            "edit_ms": percentiles(&mut self.edit),
            "preparation_ms": percentiles(&mut self.preparation),
            "draw_and_readback_ms": percentiles(&mut self.draw),
            "wgpu_prepare_ms": percentiles(&mut self.wgpu_prepare),
            "gpu_lighting_passes_ms": percentiles(&mut self.gpu_lighting),
            "edit_to_readback_ms": percentiles(&mut self.total),
        })
    }
}

#[test]
#[ignore = "requires a native wgpu adapter and the external Village manifest"]
fn village_resident_drag_matches_full_quality_rebuilds() -> Result<()> {
    let (mut session, index, camera, initial) = village_fixture()?;
    let serialized = session.manifest_json()?;
    let mut preview = village_preview()?;
    move_comparison(&mut session, index, camera, initial, &mut preview)?;
    assert_eq!(session.manifest_json()?, serialized);
    Ok(())
}

fn village_fixture() -> Result<(
    EditSession,
    usize,
    EditorCamera,
    zeph_render::EntityTransform,
)> {
    let path = PathBuf::from(
        std::env::var_os("ZEPH_VILLAGE_MANIFEST").context("Set ZEPH_VILLAGE_MANIFEST")?,
    );
    let session = EditSession::load_manifest(&path)?;
    let index = session.project().scene_index(Some(SCENE))?;
    let camera = EditorCamera::from_pose(
        session.project().scenes[index]
            .cameras
            .find("finished-look")
            .context("Missing Village finished-look camera")?
            .pose,
    )?;
    let entity = session.project().scenes[index]
        .entities()
        .and_then(|scene| scene.entities.iter().find(|entity| entity.id == PROP))
        .context("Missing Village prop node-0455")?;
    let transform = entity.transform;
    Ok((session, index, camera, transform))
}

fn village_preview() -> Result<ScenePreview<OffscreenTarget>> {
    let preview = ScenePreview::new(OffscreenTarget {
        gpu: WgpuOffscreen::new_with_options(
            SIZE,
            zeph_rhi::Options {
                gpu_timing: true,
                ..Default::default()
            },
        )?,
        extent: SIZE,
    });
    eprintln!(
        "Village offscreen adapter {} at {}x{}",
        preview.target.gpu.adapter_name(),
        SIZE.width,
        SIZE.height
    );
    Ok(preview)
}

fn move_comparison(
    session: &mut EditSession,
    index: usize,
    camera: EditorCamera,
    initial: zeph_render::EntityTransform,
    preview: &mut ScenePreview<OffscreenTarget>,
) -> Result<()> {
    let mut measurements = [Measurements::default(), Measurements::default()];
    let mut reference: Option<Vec<egui::Color32>> = None;
    let mut finishes = Vec::new();
    for (resident, commit) in [(false, true), (true, true), (true, false), (false, false)] {
        preview.select(session.project(), index)?;
        let initial_image = preview.render_with_camera(session.project(), index, Some(&camera))?;
        if resident {
            let start = Instant::now();
            assert!(
                preview
                    .scene_renderer_mut()
                    .unwrap()
                    .begin_indexed_translation(session.project(), &[PROP])?,
                "Village prop did not enter the resident path"
            );
            eprintln!(
                "Village resident begin {:.3} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
        session.begin_transaction()?;
        let mut final_image = None;
        let results = &mut measurements[usize::from(resident)];
        for sample in 1..=SAMPLES {
            let mut transform = initial;
            transform.translation[0] += sample as f32 * 0.075;
            let start = Instant::now();
            session.preview_transaction([EditCommand::SetEntityTransform {
                scene: SCENE.into(),
                entity: PROP.into(),
                transform,
            }])?;
            let edited = Instant::now();
            if resident {
                preview
                    .scene_renderer_mut()
                    .unwrap()
                    .update_indexed_translation(session.project())?;
            } else {
                preview.select(session.project(), index)?;
            }
            let prepared = Instant::now();
            final_image =
                Some(preview.render_with_camera(session.project(), index, Some(&camera))?);
            let rendered = Instant::now();
            let ms = |start: Instant, end: Instant| (end - start).as_secs_f64() * 1000.0;
            results.edit.push(ms(start, edited));
            results.preparation.push(ms(edited, prepared));
            results.draw.push(ms(prepared, rendered));
            results.total.push(ms(start, rendered));
            if let Some(duration) = preview.target.gpu.renderer_prepare_time() {
                results.wgpu_prepare.push(duration.as_secs_f64() * 1000.0);
            }
            if let Some(passes) = preview.target.gpu.last_lighting_timings() {
                results
                    .gpu_lighting
                    .push(passes.into_iter().sum::<f64>() / 1_000_000.0);
            }
        }
        let final_image = final_image.unwrap();
        assert_ne!(
            initial_image.pixels, final_image.pixels,
            "The prop must visibly move"
        );
        if let Some(baseline) = &reference {
            let changed = final_image
                .pixels
                .iter()
                .zip(baseline)
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(changed, 0, "Village final frame differs from rebuild");
        } else {
            reference = Some(final_image.pixels);
        }
        if commit {
            assert!(session.commit_transaction()?);
        } else {
            session.cancel_transaction()?;
        }
        let start = Instant::now();
        if resident {
            preview
                .scene_renderer_mut()
                .unwrap()
                .finish_indexed_translation(session.project())?;
        } else {
            preview.select(session.project(), index)?;
        }
        let prepared = start.elapsed().as_secs_f64() * 1000.0;
        let frame = preview.render_with_camera(session.project(), index, Some(&camera))?;
        let completed = start.elapsed().as_secs_f64() * 1000.0;
        let expected = if commit {
            reference.as_ref().unwrap()
        } else {
            &initial_image.pixels
        };
        assert!(frame.pixels == *expected, "drag completion pixels differ");
        finishes.push(json!({
            "resident": resident,
            "committed": commit,
            "preparation_ms": prepared,
            "to_offscreen_readback_ms": completed,
        }));
        if commit {
            session.execute(EditCommand::Undo {})?;
        }
    }
    println!(
        "{}",
        json!({
            "rebuild": measurements[0].summary(),
            "resident_translation": measurements[1].summary(),
            "completion": finishes,
        })
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter and the external Village manifest"]
fn village_rotate_and_scale_reuse_matches_full_rebuilds() -> Result<()> {
    let (mut session, index, camera, initial) = village_fixture()?;
    let serialized = session.manifest_json()?;
    let mut preview = village_preview()?;
    let mut reference = Vec::<(Vec<egui::Color32>, usize)>::new();
    let mut samples = Vec::new();
    #[cfg(feature = "profile-spans")]
    let profile = std::env::var_os("ZEPH_VILLAGE_PREPARE_PROFILE")
        .map(|_| crate::scope_profile::start(PREPARE_SCOPES));
    for (reuse, retained) in [(false, false), (true, false), (true, true)] {
        preview.select(session.project(), index)?;
        #[cfg(feature = "profile-spans")]
        if profile.is_some() {
            take_prepare_sample();
        }
        let original = preview
            .render_with_camera(session.project(), index, Some(&camera))?
            .pixels;
        if retained {
            assert!(
                preview
                    .scene_renderer_mut()
                    .context("missing Village renderer")?
                    .begin_indexed_deformation(session.project(), &[PROP])?
            );
        }
        session.begin_transaction()?;
        for (pose, (rotation, stretch)) in [(17.0, 1.0), (33.0, 1.0), (0.0, 1.3), (0.0, -0.8)]
            .into_iter()
            .enumerate()
        {
            let mut transform = initial;
            transform.rotation_degrees[1] += rotation;
            transform.scale[0] *= stretch;
            session.preview_transaction([EditCommand::SetEntityTransform {
                scene: SCENE.into(),
                entity: PROP.into(),
                transform,
            }])?;
            let start = Instant::now();
            if retained {
                assert!(preview.update_indexed_deformation(session.project(), false));
            } else if reuse {
                preview.rebuild(session.project(), index)?;
            } else {
                preview.select(session.project(), index)?;
            }
            let prepare_ms = start.elapsed().as_secs_f64() * 1000.0;
            let image = preview
                .render_with_camera(session.project(), index, Some(&camera))?
                .pixels;
            let readback_ms = start.elapsed().as_secs_f64() * 1000.0;
            let wgpu_prepare_ms = preview
                .target
                .gpu
                .renderer_prepare_time()
                .context("missing wgpu preparation timing")?
                .as_secs_f64()
                * 1000.0;
            let mesh_upload_bytes = preview.target.gpu.indexed_mesh_upload_bytes();
            assert_ne!(image, original, "pose {pose} must visibly change the prop");
            if reuse {
                assert!(
                    image == reference[pose].0,
                    "pose {pose} differs from a full rebuild"
                );
                assert!(
                    mesh_upload_bytes < reference[pose].1,
                    "pose {pose} replaced the full mesh buffer"
                );
            } else {
                reference.push((image, mesh_upload_bytes));
            }
            samples.push(json!({"reuse": reuse, "retained_world": retained,
                "rotation_degrees": rotation, "scale_x": stretch,
                "prepare_ms": prepare_ms, "wgpu_prepare_ms": wgpu_prepare_ms,
                "mesh_upload_bytes": mesh_upload_bytes,
                "to_offscreen_readback_ms": readback_ms}));
            #[cfg(feature = "profile-spans")]
            if profile.is_some() {
                let scopes = if retained {
                    let scopes = crate::scope_profile::take_sample();
                    assert!(!scopes.contains_key("Build scene world"));
                    json!(scopes)
                } else {
                    take_prepare_sample()
                };
                samples.last_mut().unwrap()["prepare_spans_ms"] = scopes;
            }
        }
        session.cancel_transaction()?;
        if retained {
            assert!(preview.update_indexed_deformation(session.project(), true));
            let restored = preview
                .render_with_camera(session.project(), index, Some(&camera))?
                .pixels;
            assert!(
                restored == original,
                "canceled retained pose did not restore the image"
            );
        }
    }
    assert_eq!(session.manifest_json()?, serialized);
    println!("{}", json!({"poses": samples}));
    Ok(())
}

#[cfg(feature = "profile-spans")]
const PREPARE_SCOPES: &[&str] = &[
    "Prepare scene renderer",
    "Build scene world",
    "Check authored indexed budget",
    "Extract initial indexed pose",
    "Pack authored indexed geometry",
    "Validate authored indexed streams",
];

#[cfg(feature = "profile-spans")]
fn take_prepare_sample() -> Value {
    let sample = crate::scope_profile::take_sample();
    assert_eq!(
        sample.len(),
        PREPARE_SCOPES.len(),
        "incomplete profile: {sample:?}"
    );
    json!(sample)
}
