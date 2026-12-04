use std::time::Instant;

use anyhow::{Context, Result, ensure};
use zeph_render::{Project, SceneTextureCache};

use crate::{
    args::Args,
    camera_path::CameraPath,
    capture::{CANVAS, fixed_time},
    offscreen::{Offscreen, report_anti_aliasing},
    temporal::{History, Sample},
    textures::residency::Residency,
    timings::{Mode, Run, Scopes, Timings},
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
    scene.measure_frame_updates();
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
    let sprite = project.scenes[index].texture_id();
    let mut temporal = History::new(args.graphics.anti_aliasing);
    let mut timings = Timings::new(args);
    let bone_trigger_physics = scene.has_bone_trigger_physics();
    for frame_index in 0..count.get() {
        let (cpu, gpu, scopes) = {
            zeph_profile::scope!("Headless benchmark frame");
            let start = Instant::now();
            if frame_index > 0 && scene.has_fixed_actor_input() {
                scene.apply_input(&Default::default())?;
            }
            let time = fixed_time(u64::from(frame_index));
            let camera = camera_path.as_ref().map(|path| path.pose(frame_index));
            let fixed_pose = bone_trigger_physics || camera.is_some();
            if camera.is_some() {
                scene.advance_simulation(time)?;
            }
            let prepare_start = Instant::now();
            let mut prepare = std::time::Duration::ZERO;
            let gpu = if let Some(history) = &mut temporal {
                history.draw(
                    &mut scene,
                    project,
                    &textures,
                    Sample {
                        extent,
                        time,
                        fixed_pose,
                        camera,
                    },
                    |frame, input, continuous| {
                        prepare = prepare_start.elapsed();
                        timings.observe_frame(frame);
                        target.timed_frame_with_temporal(frame, input, continuous)
                    },
                )?
            } else {
                let frame = if let Some(camera) = camera {
                    scene.frame_at_current_pose_with_camera(project, extent, time, camera)?
                } else if fixed_pose {
                    scene.frame_at_current_pose(project, extent, time)?
                } else {
                    scene.frame(project, extent, time)?
                };
                if let Some(residency) = &mut residency {
                    residency.update(&frame, extent, frame_index, &mut target, &mut textures)?;
                }
                frame.with_textures(&textures, sprite, |frame| {
                    prepare = prepare_start.elapsed();
                    timings.observe_frame(frame);
                    target.timed_frame(frame)
                })?
            };
            let cpu = start.elapsed();
            let mut scopes = Scopes::scene(
                prepare_start.duration_since(start),
                prepare,
                scene.frame_update_time().unwrap_or_default(),
            )?;
            scopes.cpu_renderer_prepare_ns = target
                .renderer_prepare_time()
                .map(|elapsed| elapsed.as_nanos().try_into())
                .transpose()?;
            target.record_lighting_timings(&mut scopes);
            if let Some([compute, draw]) = target.last_visibility_timings() {
                scopes.gpu_visibility_compute_ns = Some(compute);
                scopes.gpu_visibility_draw_ns = Some(draw);
            }
            target.record_upload_diagnostic(&mut scopes)?;
            (cpu, gpu, scopes)
        };
        zeph_profile::frame_mark(Some(gpu));
        timings.observe_ray_shadows(target.ray_shadows_active());
        timings.record(extent, target.anti_aliasing(), cpu, Some(gpu), scopes, None)?;
    }
    timings.write(
        path,
        Run {
            args,
            project,
            scene: index,
            adapter: target.adapter_name(),
            driver: target.driver_info(),
            mode: Mode::Headless,
        },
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
    if let Some(residency) = &residency {
        residency.report();
    }
    Ok(())
}
