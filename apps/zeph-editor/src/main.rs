mod editor;
mod preview;

#[cfg(test)]
mod viewport_test;

use std::{env, path::PathBuf, sync::Arc};

use anyhow::{Context, Result, anyhow, ensure};
use eframe::{egui, egui_wgpu, wgpu};
use zeph_render::editing::EditSession;

const HELP: &str = "Usage: zeph-editor <project-dir>";

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let root = args.next().context(HELP)?;
    if root == "--help" || root == "-h" {
        println!("{HELP}");
        return Ok(());
    }
    ensure!(args.next().is_none(), "{HELP}");
    let root = PathBuf::from(root);
    let session = EditSession::load(&root)?;
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1370.0, 850.0])
            .with_min_inner_size([880.0, 610.0]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let defaults = Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = defaults(adapter);
            descriptor.required_features |=
                adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
            descriptor
        });
    }
    eframe::run_native(
        "Zeph3D Editor",
        options,
        Box::new(move |context| Ok(Box::new(editor::EditorApp::new(context, session, &root)))),
    )
    .map_err(|error| anyhow!("{error}"))
}
