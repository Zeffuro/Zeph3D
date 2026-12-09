use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::editor::assets::starter_font_atlas;

#[cfg(test)]
mod tests;

const MANIFEST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/paper-grove-trail.project.json"
));

macro_rules! showcase_files {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"), "/../../projects/showcase/", $path
        )))),+]
    };
}

const FILES: &[(&str, &[u8])] = showcase_files![
    "assets/mesh/grove-rock.zasset",
    "assets/mesh/waystation-block.zasset",
    "assets/texture/grove-red-flag.zasset",
    "assets/texture/grove-walker-idle.zasset",
    "assets/texture/grove-walker-step-a.zasset",
    "assets/texture/grove-walker-step-b.zasset",
    "assets/texture/tree-pine-default-a.zasset",
    "assets/ui/paper-grove-trail.json",
    "source/grove-red-flag.png",
    "source/grove-rock.glb",
    "source/grove-walker-idle.png",
    "source/grove-walker-step-a.png",
    "source/grove-walker-step-b.png",
    "source/tree-pine-default-a.png",
    "source/waystation/block.gltf",
];

const ASSET_NOTICES: &str = concat!(
    "Kenney Nature Kit 2.1 (pine and rocks), CC0 1.0\n",
    "https://kenney.nl/assets/nature-kit\n",
    "Kenney New Platformer Pack 1.1 (walker and flag), CC0 1.0\n",
    "https://kenney.nl/assets/new-platformer-pack\n",
    "https://creativecommons.org/publicdomain/zero/1.0/\n\n",
    "The Waystation block is distributed under the Zeph3D MIT license.\n\n",
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../LICENSE")),
);

fn files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    FILES
        .iter()
        .copied()
        .chain([("assets/texture/shaped-ui-font.zasset", starter_font_atlas())])
}

pub(super) fn write_files(root: &Path) -> Result<Value> {
    let manifest = serde_json::from_str(MANIFEST).context("Read the Paper Grove Trail template")?;
    for folder in [
        "assets/mesh",
        "assets/texture",
        "assets/ui",
        "source/waystation",
    ] {
        fs::create_dir(root.join(folder)).with_context(|| format!("Create {folder}"))?;
    }
    for (path, bytes) in files().chain([
        ("Asset Notices.txt", ASSET_NOTICES.as_bytes()),
        ("Font Notices.txt", zeph_render::FONT_NOTICES.as_bytes()),
    ]) {
        fs::write(root.join(path), bytes).with_context(|| format!("Write {path}"))?;
    }
    Ok(manifest)
}
