mod args;
mod audio;
mod benchmark;
mod camera_path;
mod capture;
mod input;
mod offscreen;
mod overview;
mod player;
mod replay;
mod temporal;
mod textures;
mod timings;

use std::{process::ExitCode, time::Duration};

use anyhow::{Context, Result, ensure};
use args::{Args, Capture};
use winit::event_loop::EventLoop;
use zeph_render::{Project, SceneRenderer, SceneTextureCache};
use zeph_rhi::{Extent, TextureSlots};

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
    let project = if args.project.is_dir() {
        Project::load(&args.project)?
    } else {
        Project::load_manifest(&args.project)?
    };
    if let Some(ticks) = args.animation_events {
        return report_animation_events(&args, &project, ticks);
    }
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
    let playback = args
        .input_replay
        .as_deref()
        .map(|path| replay::run(&args, &project, path))
        .transpose()?;
    if args.capture.is_some() {
        return capture::run(&args, &project, playback);
    }
    if playback.is_some() {
        return Ok(());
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

fn report_animation_events(args: &Args, project: &Project, ticks: u32) -> Result<()> {
    let index = project.scene_index(args.scene.as_deref())?;
    let definition = &project.scenes[index];
    let mut scene = args.make_scene(project, index)?;
    ensure!(
        definition.animation_playback().is_some() || scene.entity_animation_events().is_some(),
        "scene {} must use skinned animation for --animation-events",
        definition.id
    );
    for tick in 0..=u64::from(ticks) {
        if tick != 0 && scene.has_fixed_actor_input() {
            scene.apply_player_inputs(Default::default())?;
        }
        scene.advance_simulation(capture::fixed_time(tick))?;
    }
    let report = if let Some(events) = scene.animation_events() {
        serde_json::to_value(events)?
    } else {
        let events = scene
            .entity_animation_events()
            .context("missing animation event snapshot")?;
        serde_json::to_value(events)?
    };
    println!("{report}");
    Ok(())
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
    let mut textures = SceneTextureCache::default();
    let mut validation_handles = TextureSlots::default();
    for (index, scene) in project.scenes.iter().enumerate() {
        let mut check = || -> Result<String> {
            audio::check(project, scene)?;
            let mut renderer = SceneRenderer::new(project, index)?;
            let validates_material_draws = scene.is_lighting()
                || scene.is_visibility()
                || scene.animation_playback().is_some();
            if validates_material_draws {
                renderer.prepare_textures(project, &mut textures, |_| {
                    Ok(validation_handles.insert(()))
                })?;
            }
            renderer.frame(project, extent, Duration::ZERO)?;
            if renderer.has_fixed_actor_input() {
                renderer.apply_input(Default::default())?;
            }
            let frame = renderer.frame(project, extent, Duration::from_millis(17))?;
            let count = frame.vertex_count();
            if frame.visibility_instances().is_some() {
                return frame.with_textures(&textures, scene.texture_id(), |frame| {
                    frame.validate()?;
                    let batch = frame
                        .visibility
                        .context("missing scene visibility instances")?;
                    let visible = batch
                        .instances()
                        .iter()
                        .filter(|instance| batch.view.contains(instance))
                        .count();
                    Ok(format!(
                        "{visible}/{} visibility instances",
                        batch.instance_count()
                    ))
                });
            }
            if validates_material_draws {
                frame.with_textures(&textures, scene.texture_id(), |frame| frame.validate())?;
            }
            Ok(format!("{count} vertices"))
        };
        let summary = check().with_context(|| format!("check scene {}", scene.id))?;
        println!("{}: {summary}", scene.id);
    }
    println!("Checked {} scene(s)", project.scenes.len());
    Ok(())
}
