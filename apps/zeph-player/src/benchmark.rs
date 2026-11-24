use std::time::Instant;

use anyhow::{Context, Result, ensure};
use zeph_render::{Project, SceneTextureCache};

use crate::{
    args::Args,
    camera_path::CameraPath,
    capture::{CANVAS, fixed_time},
    offscreen::{Offscreen, report_anti_aliasing},
    temporal::{History, Sample},
    textures::upload_offscreen,
    timings::{Mode, Timings},
};

pub(super) fn run(args: &Args, project: &Project) -> Result<()> {
    let path = args
        .timing_output
        .as_ref()
        .context("missing headless timing output")?;
    ensure!(
        !path.try_exists()?,
        "timings already exist at {}",
        path.display()
    );
    let count = args.frames.context("missing headless frame count")?;
    let index = project.scene_index(args.scene.as_deref())?;
    let camera_path = args
        .camera_path
        .as_deref()
        .map(|path| CameraPath::load(path, &project.scenes[index]))
        .transpose()?;
    if let Some(path) = &camera_path {
        ensure!(
            count.get() == path.frame_count(),
            "--frames must match the camera path's {} frames",
            path.frame_count()
        );
    }
    let extent = args.render_size.unwrap_or(CANVAS);
    let mut scene = args.make_scene(project, index)?;
    let mut target = Offscreen::for_args(args, extent)?;
    let mut textures = SceneTextureCache::default();
    scene.prepare_textures_batched(project, &mut textures, |sources| {
        upload_offscreen(&mut target, sources, args.texture_rgba8)
    })?;
    let sprite = project.scenes[index].texture_id();
    let mut temporal = History::new(args.graphics.anti_aliasing);
    let mut timings = Timings::default();
    for frame_index in 0..count.get() {
        let (cpu, gpu) = {
            zeph_profile::scope!("Headless benchmark frame");
            let start = Instant::now();
            if frame_index > 0 && scene.has_fixed_actor_input() {
                scene.apply_input(Default::default())?;
            }
            let time = fixed_time(u64::from(frame_index));
            let camera = camera_path.as_ref().map(|path| path.pose(frame_index));
            if camera.is_some() {
                scene.advance_simulation(time)?;
            }
            let gpu = if let Some(history) = &mut temporal {
                history.draw(
                    &mut scene,
                    project,
                    &textures,
                    Sample {
                        extent,
                        time,
                        fixed_pose: camera.is_some(),
                        camera,
                    },
                    |frame, input, continuous| {
                        target.timed_frame_with_temporal(frame, input, continuous)
                    },
                )?
            } else {
                let frame = if let Some(camera) = camera {
                    scene.frame_at_current_pose_with_camera(project, extent, time, camera)?
                } else {
                    scene.frame(project, extent, time)?
                };
                frame.with_textures(&textures, sprite, |frame| target.timed_frame(frame))?
            };
            (start.elapsed(), gpu)
        };
        zeph_profile::frame_mark(Some(gpu));
        timings.record(extent, target.anti_aliasing(), cpu, Some(gpu))?;
    }
    timings.write(
        path,
        target.adapter_name(),
        target.driver_info(),
        Mode::Headless,
    )?;
    let effective = target.anti_aliasing();
    if temporal.is_some() {
        report_anti_aliasing(args.graphics.anti_aliasing, effective);
    }
    println!(
        "Headless {} on {}: {count} frames rendered (AA {})",
        args.backend.name(),
        target.adapter_name(),
        effective.as_str(),
    );
    if let Some(samples) = temporal.as_ref().and_then(History::samples) {
        println!("Temporal AA history: {samples} sample(s)");
    }
    target.report_ray_shadows(args);
    Ok(())
}
