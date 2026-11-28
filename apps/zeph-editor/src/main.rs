#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod editor;
mod platform;
mod preview;
#[cfg(any(windows, test))]
mod workbench_surface;

#[cfg(all(test, feature = "profile-spans"))]
mod scope_profile;
#[cfg(test)]
mod viewport_test;

use std::{
    env,
    ffi::OsString,
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, anyhow, ensure};
use eframe::{egui, egui_wgpu, wgpu};

const HELP: &str = "Usage: zeph-editor [--state-dir DIRECTORY] [--control-stdio | --control-live] [project-dir-or-manifest]";

fn app_icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        const SIZE: u32 = 32;
        let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
        for y in 0..SIZE as i32 {
            for x in 0..SIZE as i32 {
                let bar = (7..25).contains(&x) && ((7..11).contains(&y) || (21..25).contains(&y));
                let diagonal = (10..22).contains(&y) && (x + y - 31).abs() <= 2;
                let pixel = if bar || diagonal {
                    [232, 238, 250, 255]
                } else {
                    [37, 45, 59, 255]
                };
                rgba.extend(pixel);
            }
        }
        Arc::new(egui::IconData {
            rgba,
            width: SIZE,
            height: SIZE,
        })
    })
    .clone()
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(windows)]
    let command_line = args.iter().any(|arg| {
        matches!(
            arg.to_str(),
            Some("--control-stdio" | "--control-live" | "--help" | "-h")
        )
    });
    #[cfg(windows)]
    if command_line {
        platform::attach_parent_console();
    }
    if let Err(error) = run(args.into_iter()) {
        let message = format!("{error:#}");
        #[cfg(windows)]
        if !command_line {
            platform::startup_error(&message);
            return ExitCode::FAILURE;
        }
        eprintln!("zeph-editor: {message}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    zeph_showcase_game::register()?;
    let mut first = args.next();
    let state_directory = if first.as_deref().is_some_and(|arg| arg == "--state-dir") {
        let path = std::path::absolute(PathBuf::from(args.next().context(HELP)?))?;
        first = args.next();
        Some(path)
    } else {
        None
    };
    if first
        .as_deref()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!("{HELP}");
        return Ok(());
    }
    let headless = first.as_deref().is_some_and(|arg| arg == "--control-stdio");
    let live_control = first.as_deref().is_some_and(|arg| arg == "--control-live");
    let root = if headless || live_control {
        Some(args.next().context(HELP)?)
    } else {
        first
    };
    ensure!(args.next().is_none(), "{HELP}");
    let path = root.map(PathBuf::from);
    let opening = if headless || live_control {
        Some(editor::Document::load(path.as_deref().context(HELP)?)?)
    } else {
        None
    };
    if headless {
        let (document, session) = opening.context(HELP)?;
        let root = document.root().to_owned();
        return editor::run_control(document, session, &root, state_directory);
    }
    let startup_path = path.filter(|_| !live_control);
    let state_directory = state_directory.or_else(editor::default_state_directory);
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(app_icon())
            .with_inner_size([1370.0, 850.0])
            .with_min_inner_size([880.0, 610.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    #[cfg(windows)]
    workbench_surface::configure(&mut options.wgpu_options);
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let defaults = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = defaults(adapter);
            descriptor.required_features |= adapter.features()
                & (wgpu::Features::TEXTURE_COMPRESSION_BC
                    | wgpu::Features::INDIRECT_FIRST_INSTANCE
                    | wgpu::Features::TIMESTAMP_QUERY
                    | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
            descriptor
        });
    }
    eframe::run_native(
        "Zeph3D Editor",
        options,
        Box::new(move |context| {
            Ok(Box::new(editor::LaunchApp::new(
                context,
                opening,
                startup_path,
                state_directory,
                live_control,
            )))
        }),
    )
    .map_err(|error| anyhow!("{error}"))
}
