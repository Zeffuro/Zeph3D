use std::path::{Path, PathBuf};

use eframe::egui;
use url::Url;
use zeph_asset::{AssetId, MAX_SCRIPT_SOURCE_BYTES, RuntimeAssetDir};

use super::{AssetBrowser, ScriptDocument, ScriptEditor, ScriptFile, language::Location};

impl ScriptEditor {
    pub(super) fn follow_definition(
        &mut self,
        ctx: &egui::Context,
        assets: &AssetBrowser,
        root: Option<&Path>,
    ) {
        let Some(source) = self.active else { return };
        let luau = self.documents[source].is_luau();
        let language = if luau {
            &mut self.language
        } else {
            &mut self.rust_language
        };
        let Some(locations) = language.take_definition() else {
            return;
        };
        for location in locations {
            if let Some((index, byte)) = self.definition_target(assets, root, source, location) {
                self.activate(Some(index));
                let target = &self.documents[index];
                if luau {
                    &mut self.language
                } else {
                    &mut self.rust_language
                }
                .jump_to_byte(target, byte);
                ctx.request_repaint();
                return;
            }
        }
        if luau {
            &mut self.language
        } else {
            &mut self.rust_language
        }
        .definition_not_found();
        ctx.request_repaint();
    }

    fn definition_target(
        &mut self,
        assets: &AssetBrowser,
        root: Option<&Path>,
        source: usize,
        location: Location,
    ) -> Option<(usize, usize)> {
        let path = location.uri().to_file_path().ok()?;
        let origin = &self.documents[source];
        if file_path(&origin.path)? == path {
            return Some((source, location.byte(&origin.text)?));
        }
        let file = if origin.is_luau() {
            luau_file(root?, &path)?
        } else {
            rust_file(origin, &path)?
        };
        let disk = ScriptDocument::load(assets, file.id, file.module).ok()?;
        if file_path(&disk.path)? != path {
            return None;
        }
        if let Some((index, open)) = self
            .documents
            .iter()
            .enumerate()
            .find(|(_, open)| open.id == disk.id && open.module == disk.module)
        {
            if open.path != disk.path
                || open.text.len() > MAX_SCRIPT_SOURCE_BYTES
                || (open.is_luau() || !open.is_dirty()) && open.text != disk.text
            {
                return None;
            }
            return Some((index, location.byte(&open.text)?));
        }
        let byte = location.byte(&disk.text)?;
        let index = self.documents.len();
        self.documents.push(disk);
        Some((index, byte))
    }
}

fn file_path(path: &Path) -> Option<PathBuf> {
    Url::from_file_path(path).ok()?.to_file_path().ok()
}

fn luau_file(root: &Path, path: &Path) -> Option<ScriptFile> {
    let assets = root.join("assets");
    let relative = path.strip_prefix(file_path(&assets)?).ok()?;
    if relative.extension()?.to_str()? != "luau" {
        return None;
    }
    let directory = RuntimeAssetDir::open(&assets).ok()?;
    let id = directory
        .registered_id(&relative.to_str()?.replace(std::path::MAIN_SEPARATOR, "/"))
        .cloned()
        .or_else(|| {
            AssetId::parse(
                relative
                    .with_extension("")
                    .to_str()?
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            )
            .ok()
        })?;
    id.script_relative_path().ok()?;
    Some(id.into())
}

fn rust_file(origin: &ScriptDocument, path: &Path) -> Option<ScriptFile> {
    if !cfg!(feature = "wasm") {
        return None;
    }
    let src = file_path(&origin.rust_crate_dir()?.join("src"))?;
    let relative = path.strip_prefix(src).ok()?;
    if relative.extension()?.to_str()? != "rs" {
        return None;
    }
    Some(ScriptFile {
        id: origin.id.clone(),
        module: (relative != Path::new("lib.rs")).then(|| relative.to_owned()),
    })
}
