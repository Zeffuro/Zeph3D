use std::time::Instant;

use anyhow::{Context, Result, ensure};
use zeph_render::{Project, SceneTextureCache};

use crate::{
    args::Args,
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
    let mut scene = args.make_scene(project, index)?;
    let mut target = Offscreen::new(args.backend, CANVAS, args.graphics)?;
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
            let gpu = if let Some(history) = &mut temporal {
                history.draw(
                    &mut scene,
                    project,
                    &textures,
                    Sample {
                        extent: CANVAS,
                        time,
                        fixed_pose: false,
                    },
                    |frame, input, continuous| {
                        target.timed_frame_with_temporal(frame, input, continuous)
                    },
                )?
            } else {
                let frame = scene.frame(project, CANVAS, time)?;
                frame.with_textures(&textures, sprite, |frame| target.timed_frame(frame))?
            };
            (start.elapsed(), gpu)
        };
        zeph_profile::frame_mark(Some(gpu));
        timings.record(CANVAS, target.anti_aliasing(), cpu, Some(gpu))?;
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
    Ok(())
}
