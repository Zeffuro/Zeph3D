use std::time::Instant;

use anyhow::{Context, Result, ensure};
use zeph_render::Project;

use crate::{
    args::Args,
    capture::{CANVAS, fixed_time},
    offscreen::Offscreen,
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
    let texture = project.scenes[index]
        .texture_id()
        .map(|id| {
            let (_, image) = project
                .texture_assets()
                .find(|(candidate, _)| *candidate == id)
                .with_context(|| format!("missing cooked texture {id}"))?;
            upload_offscreen(&mut target, image, args.texture_rgba8)
                .with_context(|| format!("prepare benchmark texture {id}"))
        })
        .transpose()?;
    let mut timings = Timings::default();
    for frame_index in 0..count.get() {
        let (cpu, gpu) = {
            zeph_profile::scope!("Headless benchmark frame");
            let start = Instant::now();
            let frame = scene.frame(project, CANVAS, fixed_time(u64::from(frame_index)))?;
            let gpu = frame.with_frame(texture, |frame| target.timed_frame(frame))?;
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
    println!(
        "Headless {} on {}: {count} frames rendered (AA {})",
        args.backend.name(),
        target.adapter_name(),
        target.anti_aliasing().as_str(),
    );
    Ok(())
}
