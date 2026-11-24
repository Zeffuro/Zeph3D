use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};

use super::{
    Editor,
    theme::{self, Palette},
};

const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Settings {
    pub theme: Palette,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<PathBuf>,
}

impl Settings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate_font(&self) -> Result<()> {
        if let Some(path) = &self.font {
            load_font(path)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct FontEdit {
    committed: Option<PathBuf>,
    text: String,
}

impl FontEdit {
    pub fn show(&mut self, ui: &mut egui::Ui, current: &Settings) -> Option<Settings> {
        let mut candidate = current.clone();
        if self.committed != current.font {
            self.committed.clone_from(&current.font);
            self.text = current
                .font
                .as_ref()
                .map_or_else(String::new, |path| path.display().to_string());
        }
        ui.horizontal(|ui| {
            ui.label("Color scheme");
            egui::ComboBox::from_id_salt("editor-color-scheme")
                .selected_text(candidate.theme.label())
                .show_ui(ui, |ui| {
                    for palette in Palette::ALL {
                        ui.selectable_value(&mut candidate.theme, palette, palette.label());
                    }
                });
        });
        ui.label("Editor font file");
        ui.add(
            egui::TextEdit::singleline(&mut self.text)
                .hint_text("Path to a .ttf or .otf file")
                .desired_width(300.0)
                .char_limit(4096),
        );
        let path = self.text.trim();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!path.is_empty(), egui::Button::new("Apply font"))
                .clicked()
            {
                candidate.font = Some(PathBuf::from(path));
            }
            if ui
                .add_enabled(
                    current.font.is_some(),
                    egui::Button::new("Use default font"),
                )
                .clicked()
            {
                candidate.font = None;
            }
        });
        (candidate != *current).then_some(candidate)
    }
}

impl Editor {
    pub(super) fn sync_appearance(&mut self, ctx: &egui::Context) {
        let settings = &self.extensions.current().appearance;
        theme::configure(ctx, settings.theme);
        let id = egui::Id::new("zeph-editor-font");
        let requested = egui::Id::new(&settings.font);
        if ctx.data(|data| data.get_temp::<egui::Id>(id)) == Some(requested) {
            return;
        }
        ctx.data_mut(|data| data.insert_temp(id, requested));
        let mut definitions = egui::FontDefinitions::default();
        if let Some(path) = &settings.font {
            match load_font(path) {
                Ok(bytes) => {
                    let name = "zeph-user-font".to_owned();
                    definitions
                        .font_data
                        .insert(name.clone(), Arc::new(egui::FontData::from_owned(bytes)));
                    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                        definitions
                            .families
                            .entry(family)
                            .or_default()
                            .insert(0, name.clone());
                    }
                }
                Err(error) => self.error = Some(format!("Editor font: {error:#}")),
            }
        }
        ctx.set_fonts(definitions);
    }
}

fn load_font(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_absolute(), "Choose an absolute font file path");
    ensure!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("ttf") || ext.eq_ignore_ascii_case("otf")
            }),
        "Choose a .ttf or .otf font file"
    );
    let file = File::open(path).with_context(|| format!("Open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_FONT_BYTES,
        "Choose a font file up to 32 MiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_FONT_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FONT_BYTES,
        "Font file exceeds 32 MiB"
    );
    ab_glyph::FontRef::try_from_slice(&bytes).context("Invalid font file")?;
    Ok(bytes)
}
