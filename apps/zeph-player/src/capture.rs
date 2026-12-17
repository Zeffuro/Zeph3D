use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use zeph_render::{Project, SceneRenderer, SceneTextureCache, ascii};
use zeph_rhi::{Extent, Frame, HdrMotion, MotionVertex, TEMPORAL_SAMPLES, TemporalInput};
use zeph_schedule::FIXED_HZ;

use crate::{
    args::{Args, Capture},
    audio,
    offscreen::Offscreen,
    overview::{OVERVIEW_NAME, Overview},
    replay::Playback,
    temporal::{History, Sample},
    textures::upload_offscreen,
};

mod sequence;

pub(super) const CANVAS: Extent = Extent {
    width: 960,
    height: 600,
};

pub(super) fn run(args: &Args, project: &Project, mut playback: Option<Playback>) -> Result<()> {
    let capture = args
        .capture
        .as_ref()
        .context("missing capture destination")?;
    let targets = match capture {
        Capture::Sequence(directory) => return sequence::run(args, project, directory),
        Capture::Audio(path) => {
            let index = project.scene_index(args.scene.as_deref())?;
            return audio::capture(project, &project.scenes[index], path)
                .with_context(|| format!("capture audio to {}", path.display()));
        }
        Capture::Scene(path) => {
            ensure!(
                !path.try_exists()?,
                "capture already exists at {}",
                path.display()
            );
            vec![(project.scene_index(args.scene.as_deref())?, path.clone())]
        }
        Capture::All(directory) => {
            ensure!(
                !directory.try_exists()?,
                "capture directory already exists at {}",
                directory.display()
            );
            project
                .scenes
                .iter()
                .enumerate()
                .map(|(index, scene)| (index, directory.join(capture_name(&scene.id))))
                .collect()
        }
    };
    if args.graphics.gpu_timing {
        ensure!(
            targets.len() == 1 && project.scenes[targets[0].0].is_lighting(),
            "--capture --gpu-timing requires one HDR lighting scene"
        );
    }

    let canvas = args.capture_size.unwrap_or(CANVAS);
    let color_ascii = args.ascii == Some(zeph_rhi::ascii::Source::Color);
    let render_size = if color_ascii {
        Extent {
            width: canvas.width / ascii::CELL_WIDTH,
            height: canvas.height / ascii::CELL_HEIGHT,
        }
    } else {
        canvas
    };
    let mut output = if let Some(source) = args.ascii.filter(|_| !color_ascii) {
        Offscreen::new_with_ascii_source(args.backend, render_size, args.graphics, source)?
    } else {
        Offscreen::for_args(args, render_size)?
    };
    let mut textures = SceneTextureCache::default();
    let mut temporal = History::new(args.graphics.anti_aliasing);
    let mut temporal_results = Vec::new();
    let staging = if let Capture::All(directory) = capture {
        Some(
            tempfile::Builder::new()
                .prefix(".zeph-captures-")
                .tempdir_in(parent(directory))?,
        )
    } else {
        None
    };
    let aa = if temporal.is_some() {
        "taa requested"
    } else {
        output.anti_aliasing().as_str()
    };
    println!(
        "Headless {} on {} (AA {aa})",
        args.backend.name(),
        output.adapter_name()
    );
    let tick = u64::from(
        playback
            .as_ref()
            .map_or_else(|| args.capture_tick.unwrap_or(0), |playback| playback.ticks),
    );
    let mut overview = staging
        .as_ref()
        .filter(|_| args.overview)
        .map(|dir| Overview::new(dir.path(), &project.title, targets.len(), tick))
        .transpose()?;
    for (index, path) in &targets {
        let index = *index;
        let id = &project.scenes[index].id;
        let mut scene = if let Some(playback) = playback.take() {
            playback.scene
        } else {
            let mut scene = args.make_scene(project, index)?;
            let fixed_pose = scene.has_bone_trigger_physics();
            for step in 0..tick {
                let time = fixed_time(step);
                if fixed_pose {
                    scene.frame_at_current_pose(project, canvas, time)?;
                } else {
                    scene.frame(project, canvas, time)?;
                }
                if scene.has_fixed_actor_input() {
                    scene.apply_input(&Default::default())?;
                }
            }
            scene
        };
        let formats = crate::textures::compact(project);
        scene.prepare_textures_batched(project, &mut textures, |sources| {
            upload_offscreen(&mut output, sources, args.texture_rgba8, &formats)
        })?;
        for atlas in textures.drain_retired_material_atlases() {
            output.unload_texture(atlas)?;
        }
        let time = fixed_time(tick);
        let pixels = if let Some(history) = &mut temporal {
            history.invalidate();
            let pixels = temporal_capture(
                &mut output,
                history,
                &mut scene,
                project,
                &textures,
                time,
                canvas,
            );
            temporal_results.push((output.anti_aliasing(), history.samples()));
            pixels
        } else {
            let scene_frame = scene.frame_at_current_pose(project, canvas, time)?;
            scene_frame.with_textures(&textures, project.scenes[index].texture_id(), |frame| {
                if args.graphics.gpu_timing {
                    timed_lighting_capture(&mut output, frame)
                } else {
                    output.draw_rgba8(frame)
                }
            })
        }
        .with_context(|| format!("capture scene {id}"))?;
        let (size, pixels) = if color_ascii {
            ascii::resolve(render_size, &pixels)?
        } else {
            (canvas, pixels)
        };
        let staged = staging.as_ref().map(|directory| {
            directory
                .path()
                .join(path.file_name().expect("capture has a filename"))
        });
        write_png(staged.as_deref().unwrap_or(path), size, &pixels)
            .with_context(|| format!("save image {}", path.display()))?;
        if let Some(overview) = &mut overview {
            overview.add(
                index,
                &project.scenes[index].title,
                id,
                &capture_name(id),
                size,
                &pixels,
            )?;
        }
    }
    if let Some(overview) = overview {
        overview.finish()?;
    }
    if let (Capture::All(directory), Some(staging)) = (capture, staging) {
        zeph_fs::install_directory(staging.path(), directory)
            .with_context(|| format!("install capture directory {}", directory.display()))?;
        let _ = staging.keep();
        if args.overview {
            println!("Overview -> {}", directory.join(OVERVIEW_NAME).display());
        }
    }
    for (slot, (index, path)) in targets.into_iter().enumerate() {
        let aa = match temporal_results.get(slot) {
            Some((mode, Some(samples))) => {
                format!(" (AA {}, {samples} temporal samples)", mode.as_str())
            }
            Some((mode, None)) => format!(" (AA {})", mode.as_str()),
            None => String::new(),
        };
        println!(
            "{} at tick {tick} -> {}{aa}",
            project.scenes[index].id,
            path.display()
        );
    }
    output.report_ray_shadows(args);
    Ok(())
}

fn temporal_capture(
    output: &mut Offscreen,
    history: &mut History,
    scene: &mut SceneRenderer,
    project: &Project,
    textures: &SceneTextureCache,
    time: Duration,
    extent: Extent,
) -> Result<Vec<u8>> {
    history.draw(
        scene,
        project,
        textures,
        Sample {
            extent,
            time,
            fixed_pose: true,
            camera: None,
        },
        |frame, input, _| {
            // A zero-duration scene sample can still process pending fixed updates.
            let (flat, materials) = match input {
                Some(TemporalInput::Hdr(motion)) => (
                    stationary_motion(motion.flat),
                    stationary_motion(motion.materials),
                ),
                Some(TemporalInput::Clip(vertices)) => (stationary_motion(vertices), Vec::new()),
                None => (Vec::new(), Vec::new()),
            };
            let stationary = input.map(|input| match input {
                TemporalInput::Hdr(_) => TemporalInput::Hdr(HdrMotion {
                    flat: &flat,
                    materials: &materials,
                }),
                TemporalInput::Clip(_) => TemporalInput::Clip(&flat),
            });
            for sample in 1..=TEMPORAL_SAMPLES {
                let continuous = sample > 1;
                let read = sample == TEMPORAL_SAMPLES || input.is_none();
                let motion = if continuous { stationary } else { input };
                let (pixels, samples) =
                    output.draw_with_temporal(frame, motion, continuous, read)?;
                if let Some(pixels) = pixels {
                    return Ok((pixels, samples));
                }
                if samples.is_none() {
                    return Ok((output.draw_rgba8(frame)?, None));
                }
            }
            anyhow::bail!("missing Temporal AA capture readback")
        },
    )
}

fn stationary_motion(vertices: &[MotionVertex]) -> Vec<MotionVertex> {
    vertices
        .iter()
        .map(|vertex| MotionVertex {
            current_clip: vertex.current_clip,
            previous_clip: vertex.current_clip,
            history_valid: 1,
        })
        .collect()
}

fn timed_lighting_capture(output: &mut Offscreen, frame: Frame<'_>) -> Result<Vec<u8>> {
    const WARMUP: usize = 12;
    const SAMPLES: usize = 48;
    let mut times = [[0.0; SAMPLES]; zeph_rhi::LIGHTING_PASSES];
    let mut pixels = Vec::new();
    for pass in 0..WARMUP + SAMPLES {
        pixels = output.draw_rgba8(frame)?;
        if let Some(sample) = pass.checked_sub(WARMUP) {
            let measured = output
                .last_lighting_timings()
                .context("missing lighting GPU timestamps")?;
            for (series, ns) in times.iter_mut().zip(measured) {
                series[sample] = ns * 1e-6;
            }
        }
    }
    println!("HDR GPU timings after {WARMUP} warmup frames and {SAMPLES} measured fixed frames");
    let bloom = frame.lighting.is_some_and(|lighting| lighting.uses_bloom());
    let ao = frame.lighting.is_some_and(|lighting| lighting.uses_ao());
    let edges = frame
        .lighting
        .is_some_and(|lighting| lighting.uses_screen_edges())
        && times[4].iter().any(|&time| time > 0.0);
    let surface = match (ao, edges) {
        (_, false) => "AO geometry",
        (false, true) => "Screen edge surface",
        (true, true) => "Shared AO and screen edge surface",
    };
    let local_shadows = frame
        .lighting
        .is_some_and(|lighting| lighting.uses_local_shadows());
    let passes = [
        ("Shadow", true),
        ("Shade", true),
        ("Tone map", true),
        ("Bloom", bloom),
        (surface, ao || edges),
        ("Local shadow", local_shadows),
    ];
    for ((name, active), mut series) in passes.into_iter().zip(times) {
        if !active {
            continue;
        }
        series.sort_unstable_by(f64::total_cmp);
        let percentile = |p: usize| series[(p * SAMPLES).div_ceil(100) - 1];
        println!(
            "{name}: p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms",
            percentile(50),
            percentile(95),
            percentile(99)
        );
    }
    Ok(pixels)
}

fn capture_name(id: &str) -> String {
    let reserved = matches!(id, "aux" | "con" | "nul" | "prn")
        || ["com", "lpt"].into_iter().any(|prefix| {
            id.strip_prefix(prefix)
                .is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
        });
    if reserved {
        format!("_{id}.png")
    } else {
        format!("{id}.png")
    }
}

pub(super) fn fixed_time(tick: u64) -> Duration {
    let nanos = (tick * 1_000_000_000).div_ceil(u64::from(FIXED_HZ));
    Duration::from_nanos(nanos)
}

fn write_png(path: &Path, extent: Extent, pixels: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(parent(path))?;
    let mut encoder = png::Encoder::new(file.as_file_mut(), extent.width, extent.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    file.persist_noclobber(path)?;
    Ok(())
}

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_capture_is_srgb_and_never_overwrites_a_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pixel.png");
        let extent = Extent {
            width: 1,
            height: 1,
        };
        write_png(&path, extent, &[15, 70, 180, 255])?;
        assert!(write_png(&path, extent, &[255; 4]).is_err());
        let file = std::io::BufReader::new(std::fs::File::open(&path)?);
        let mut reader = png::Decoder::new(file).read_info()?;
        assert_eq!(
            reader.info().srgb,
            Some(png::SrgbRenderingIntent::Perceptual)
        );
        let mut pixel = [0; 4];
        reader.next_frame(&mut pixel)?;
        assert_eq!(pixel, [15, 70, 180, 255]);
        Ok(())
    }

    #[test]
    fn reserved_windows_names_are_escaped_without_affecting_other_ids() {
        for id in ["aux", "con", "nul", "prn", "com1", "lpt9"] {
            assert_eq!(capture_name(id), format!("_{id}.png"));
        }
        assert_eq!(capture_name("com12"), "com12.png");
        assert_eq!(capture_name("physics-3d"), "physics-3d.png");
    }
}
