mod editor;
mod preview;

#[cfg(test)]
mod viewport_test;

use std::{
    env,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, anyhow, ensure};
use eframe::{egui, egui_wgpu, wgpu};

const HELP: &str = "Usage: zeph-editor [--state-dir DIRECTORY] [--control-stdio | --control-live] <project-dir-or-manifest>";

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

fn main() -> Result<()> {
    zeph_showcase_game::register()?;
    let mut args = env::args_os().skip(1);
    let mut first = args.next().context(HELP)?;
    let state_directory = if first == "--state-dir" {
        let path = std::path::absolute(PathBuf::from(args.next().context(HELP)?))?;
        first = args.next().context(HELP)?;
        Some(path)
    } else {
        None
    };
    if first == "--help" || first == "-h" {
        println!("{HELP}");
        return Ok(());
    }
    let headless = first == "--control-stdio";
    let live_control = first == "--control-live";
    let root = if headless || live_control {
        args.next().context(HELP)?
    } else {
        first
    };
    ensure!(args.next().is_none(), "{HELP}");
    let root = PathBuf::from(root);
    let (document, session) = editor::Document::load(&root)?;
    let root = document.root().to_owned();
    if headless {
        return editor::run_control(document, session, &root, state_directory);
    }
    let state_directory = state_directory.or_else(editor::default_state_directory);
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(app_icon())
            .with_inner_size([1370.0, 850.0])
            .with_min_inner_size([880.0, 610.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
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
            let mut app =
                editor::EditorApp::new(context, document, session, &root, state_directory);
            if live_control {
                app.enable_stdio_control(context.egui_ctx.clone());
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow!("{error}"))
}
