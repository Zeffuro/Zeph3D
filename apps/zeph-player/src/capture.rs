use std::{collections::HashMap, path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use zeph_render::{Project, ascii};
use zeph_rhi::{Extent, Frame};
use zeph_schedule::FIXED_HZ;

use crate::{
    args::{Args, Capture},
    audio,
    offscreen::Offscreen,
    overview::{OVERVIEW_NAME, Overview},
    textures::upload_offscreen,
};

pub(super) const CANVAS: Extent = Extent {
    width: 960,
    height: 600,
};

pub(super) fn run(args: &Args, project: &Project) -> Result<()> {
    let capture = args
        .capture
        .as_ref()
        .context("missing capture destination")?;
    let targets = match capture {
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

    let render_size = if args.ascii {
        Extent {
            width: CANVAS.width / ascii::CELL_WIDTH,
            height: CANVAS.height / ascii::CELL_HEIGHT,
        }
    } else {
        CANVAS
    };
    let mut output = Offscreen::new(args.backend, render_size, args.graphics)?;
    let mut compiled_textures = HashMap::new();
    for (id, texture) in project.texture_assets() {
        if targets
            .iter()
            .any(|(index, _)| project.scenes[*index].texture_id() == Some(id))
        {
            let handle = upload_offscreen(&mut output, texture, args.texture_rgba8)
                .with_context(|| format!("upload capture texture {id}"))?;
            compiled_textures.insert(id, handle);
        }
    }
    let staging = if let Capture::All(directory) = capture {
        Some(
            tempfile::Builder::new()
                .prefix(".zeph-captures-")
                .tempdir_in(parent(directory))?,
        )
    } else {
        None
    };
    println!(
        "Headless {} on {} (AA {})",
        args.backend.name(),
        output.adapter_name(),
        output.anti_aliasing().as_str(),
    );
    let tick = u64::from(args.capture_tick.unwrap_or(0));
    let mut overview = staging
        .as_ref()
        .filter(|_| args.overview)
        .map(|dir| Overview::new(dir.path(), &project.title, targets.len(), tick))
        .transpose()?;
    for (index, path) in &targets {
        let index = *index;
        let id = &project.scenes[index].id;
        let mut scene = args.make_scene(project, index)?;
        for step in 0..tick {
            scene.frame(project, CANVAS, fixed_time(step))?;
        }
        let scene_frame = scene.frame_at_current_pose(project, CANVAS, fixed_time(tick))?;
        let texture = project.scenes[index]
            .texture_id()
            .and_then(|id| compiled_textures.get(id).copied());
        let pixels = scene_frame
            .with_frame(texture, |frame| {
                if args.graphics.gpu_timing {
                    timed_lighting_capture(&mut output, frame)
                } else {
                    output.draw_rgba8(frame)
                }
            })
            .with_context(|| format!("capture scene {id}"))?;
        let (size, pixels) = if args.ascii {
            ascii::resolve(render_size, &pixels)?
        } else {
            (CANVAS, pixels)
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
    for (index, path) in targets {
        println!(
            "{} at tick {tick} -> {}",
            project.scenes[index].id,
            path.display()
        );
    }
    Ok(())
}

fn timed_lighting_capture(output: &mut Offscreen, frame: Frame<'_>) -> Result<Vec<u8>> {
    const WARMUP: usize = 12;
    const SAMPLES: usize = 48;
    let mut times = [[0.0; SAMPLES]; 3];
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
    for (name, mut series) in ["Shadow", "Shade", "Tone map"].into_iter().zip(times) {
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
