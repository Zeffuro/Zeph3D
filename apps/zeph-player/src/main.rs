mod args;
mod audio;
mod benchmark;
mod capture;
mod offscreen;
mod overview;
mod player;
mod textures;
mod timings;

use std::{process::ExitCode, time::Duration};

use anyhow::{Context, Result, ensure};
use args::{Args, Capture};
use winit::event_loop::EventLoop;
use zeph_render::{Project, SceneRenderer};
use zeph_rhi::Extent;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Zeph3D: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let Some(args) = Args::parse(std::env::args_os().skip(1))? else {
        println!("{}", args::HELP);
        #[cfg(all(feature = "gameplay-reload", debug_assertions))]
        println!("\n{}", args::GAMEPLAY_HELP);
        #[cfg(feature = "tracy")]
        println!("\n{}", args::TRACY_HELP);
        return Ok(());
    };
    #[cfg(feature = "tracy")]
    zeph_profile::start(
        args.tracy_wait_ms
            .map(|ms| Duration::from_millis(u64::from(ms))),
    )?;
    let project = Project::load(&args.project)?;
    if !args.lighting.is_empty() && !matches!(args.capture, Some(Capture::All(_))) {
        let index = project.scene_index(args.scene.as_deref())?;
        ensure!(
            project.scenes[index].is_lighting(),
            "select an HDR lighting scene to use lighting options"
        );
    }
    if args.check_project {
        return check_project(&project);
    }
    if args.list_scenes {
        for scene in &project.scenes {
            println!("{}\t{}", scene.id, scene.title);
        }
        return Ok(());
    }
    if args.capture.is_some() {
        return capture::run(&args, &project);
    }
    if args.headless {
        return benchmark::run(&args, &project);
    }
    let scene = if args.smoke_all {
        0
    } else {
        project.scene_index(args.scene.as_deref())?
    };
    let mut player = player::Player::new(args, project, scene)?;
    EventLoop::new()?.run_app(&mut player)?;
    player.finish()
}

fn check_project(project: &Project) -> Result<()> {
    for (id, texture) in project.texture_assets() {
        texture
            .transcode(false)
            .with_context(|| format!("decode mips of texture {id}"))?;
    }
    let extent = Extent {
        width: 960,
        height: 600,
    };
    for (index, scene) in project.scenes.iter().enumerate() {
        let check = || -> Result<String> {
            audio::check(project, scene)?;
            let mut renderer = SceneRenderer::new(project, index)?;
            renderer.frame(project, extent, Duration::ZERO)?;
            let frame = renderer.frame(project, extent, Duration::from_millis(17))?;
            let count = frame.vertex_count();
            if scene.is_visibility() {
                return frame.with_frame(None, |frame| {
                    frame.validate()?;
                    let batch = frame
                        .visibility
                        .context("missing scene visibility instances")?;
                    let visible = batch
                        .instances
                        .iter()
                        .filter(|instance| batch.view.contains(instance))
                        .count();
                    Ok(format!(
                        "{visible}/{} visibility instances",
                        batch.instances.len()
                    ))
                });
            }
            if scene.is_lighting() {
                frame.with_frame(None, |frame| frame.validate())?;
            }
            Ok(format!("{count} vertices"))
        };
        let summary = check().with_context(|| format!("check scene {}", scene.id))?;
        println!("{}: {summary}", scene.id);
    }
    println!("Checked {} scene(s)", project.scenes.len());
    Ok(())
}
