use std::path::Path;

use anyhow::{Context, Result, ensure};
use zeph_render::{Project, SceneTextureCache};
use zeph_rhi::TEMPORAL_SAMPLES;
use zeph_schedule::FIXED_HZ;

use super::{CANVAS, fixed_time, parent, write_png};
use crate::{
    args::Args,
    camera_path::CameraPath,
    offscreen::{Offscreen, report_anti_aliasing},
    temporal::{History, Sample},
    textures::residency::Residency,
};

pub(super) fn run(args: &Args, project: &Project, directory: &Path) -> Result<()> {
    ensure!(
        !directory.try_exists()?,
        "capture directory already exists at {}",
        directory.display()
    );
    let index = project.scene_index(args.scene.as_deref())?;
    let definition = &project.scenes[index];
    let path = CameraPath::load(
        args.camera_path.as_deref().context("missing camera path")?,
        definition,
    )?;
    let extent = args.capture_size.unwrap_or(CANVAS);
    let staging = tempfile::Builder::new()
        .prefix(".zeph-sequence-")
        .tempdir_in(parent(directory))?;
    let mut scene = args.make_scene(project, index)?;
    let mut target = Offscreen::for_args(args, extent)?;
    let mut textures = SceneTextureCache::default();
    let mut residency = Residency::prepare(
        &scene,
        project,
        &mut target,
        &mut textures,
        args.texture_mip_budget_mib,
        args.texture_rgba8,
    )?;
    let mut temporal = History::new(args.graphics.anti_aliasing);
    let count = path.frame_count();
    for tick in 0..count {
        let time = fixed_time(u64::from(tick));
        let camera = path.pose(tick);
        if tick != 0 && scene.has_fixed_actor_input() {
            scene.apply_input(&Default::default())?;
        }
        scene.advance_simulation(time)?;
        let pixels = if let Some(history) = &mut temporal {
            let mut draw = |read| {
                history.draw(
                    &mut scene,
                    project,
                    &textures,
                    Sample {
                        extent,
                        time,
                        fixed_pose: true,
                        camera: Some(camera),
                    },
                    |frame, input, continuous| {
                        target.draw_with_temporal(frame, input, continuous, read)
                    },
                )
            };
            if tick == 0 {
                for _ in 1..TEMPORAL_SAMPLES {
                    draw(false)?;
                }
            }
            draw(true)?.context("missing temporal sequence pixels")?
        } else {
            let frame = scene.frame_at_current_pose_with_camera(project, extent, time, camera)?;
            if let Some(residency) = &mut residency {
                residency.update(&frame, extent, tick, &mut target, &mut textures)?;
            }
            frame.with_textures(&textures, definition.texture_id(), |frame| {
                target.draw_rgba8(frame)
            })?
        };
        let image = staging.path().join(format!("frame-{tick:05}.png"));
        write_png(&image, extent, &pixels).with_context(|| format!("save frame {tick}"))?;
    }

    zeph_fs::install_directory(staging.path(), directory)
        .with_context(|| format!("install sequence directory {}", directory.display()))?;
    let _ = staging.keep();
    let effective = target.anti_aliasing();
    report_anti_aliasing(args.graphics.anti_aliasing, effective);
    println!(
        "{} on {}: {count} frames at {FIXED_HZ} FPS (AA {}) -> {}",
        definition.id,
        target.adapter_name(),
        effective.as_str(),
        directory.display()
    );
    if let Some(samples) = temporal.as_ref().and_then(History::samples) {
        println!("Temporal AA history: {samples} sample(s)");
    }
    target.report_ray_shadows(args);
    if let Some(residency) = &residency {
        residency.report();
    }
    Ok(())
}
