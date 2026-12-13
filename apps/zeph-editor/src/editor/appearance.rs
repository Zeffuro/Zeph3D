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

mod system_fonts;
use system_fonts::Face;

const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RECENT_FONTS: usize = 8;
const FONT_NOTICES: &[(&str, &str)] = &[
    ("Ubuntu Light and Noto Emoji", zeph_render::FONT_NOTICES),
    ("Hack", include_str!("../../fonts/Hack-Regular.txt")),
    (
        "Atkinson Hyperlegible",
        include_str!("../../fonts/AtkinsonHyperlegible-OFL.txt"),
    ),
    (
        "Source Sans 3",
        include_str!("../../fonts/SourceSans3-OFL.txt"),
    ),
    (
        "JetBrains Mono",
        include_str!("../../fonts/JetBrainsMono-OFL.txt"),
    ),
    (
        "Emoji Icon Font",
        include_str!("../../fonts/emoji-icon-font-MIT.txt"),
    ),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum FontPreset {
    #[default]
    UbuntuLight,
    AtkinsonHyperlegible,
    SourceSans3,
    Hack,
    JetBrainsMono,
}

impl FontPreset {
    const ALL: [Self; 5] = [
        Self::UbuntuLight,
        Self::AtkinsonHyperlegible,
        Self::SourceSans3,
        Self::Hack,
        Self::JetBrainsMono,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::UbuntuLight => "Ubuntu Light (default)",
            Self::AtkinsonHyperlegible => "Atkinson Hyperlegible",
            Self::SourceSans3 => "Source Sans 3",
            Self::Hack => "Hack",
            Self::JetBrainsMono => "JetBrains Mono",
        }
    }

    fn configure(self, definitions: &mut egui::FontDefinitions) {
        let (name, data, monospace) = match self {
            Self::UbuntuLight => return,
            Self::AtkinsonHyperlegible => (
                "Atkinson Hyperlegible",
                Some(include_bytes!("../../fonts/AtkinsonHyperlegible-Regular.ttf").as_slice()),
                false,
            ),
            Self::SourceSans3 => (
                "Source Sans 3",
                Some(include_bytes!("../../fonts/SourceSans3-Regular.ttf").as_slice()),
                false,
            ),
            Self::Hack => ("Hack", None, true),
            Self::JetBrainsMono => (
                "JetBrains Mono",
                Some(include_bytes!("../../fonts/JetBrainsMono-Regular.ttf").as_slice()),
                true,
            ),
        };
        if let Some(data) = data {
            definitions
                .font_data
                .insert(name.to_owned(), Arc::new(egui::FontData::from_static(data)));
        }
        prioritize_font(definitions, egui::FontFamily::Proportional, name);
        if monospace {
            prioritize_font(definitions, egui::FontFamily::Monospace, name);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Settings {
    pub theme: Palette,
    #[serde(skip_serializing_if = "Option::is_none")]
    font: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    font_preset: Option<FontPreset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_font: Option<Face>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    recent_system_fonts: Vec<Face>,
}

impl Settings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate_font(&self) -> Result<()> {
        ensure!(
            self.recent_system_fonts.len() <= MAX_RECENT_FONTS,
            "Too many recent editor fonts"
        );
        if let Some(face) = &self.system_font {
            load_indexed_font(&face.path, face.index)?;
        } else if let Some(path) = self.active_custom_font() {
            load_font(path)?;
        }
        Ok(())
    }

    pub fn active_custom_font(&self) -> Option<&Path> {
        self.font
            .as_deref()
            .filter(|_| self.font_preset.is_none() && self.system_font.is_none())
    }

    pub(super) fn font_selection_changed(&self, before: &Self) -> bool {
        self.system_font != before.system_font
            || self.active_custom_font() != before.active_custom_font()
    }

    fn active_preset(&self) -> Option<FontPreset> {
        if self.system_font.is_some() {
            return None;
        }
        self.font_preset
            .or_else(|| self.font.is_none().then_some(FontPreset::default()))
    }

    fn select_preset(&mut self, preset: FontPreset) {
        self.system_font = None;
        self.font_preset =
            (self.font.is_some() || preset != FontPreset::default()).then_some(preset);
    }

    fn select_system_font(&mut self, face: Face) {
        self.recent_system_fonts.retain(|recent| recent != &face);
        self.recent_system_fonts.insert(0, face.clone());
        self.recent_system_fonts.truncate(MAX_RECENT_FONTS);
        self.system_font = Some(face);
    }

    fn font_definitions(&self) -> Result<egui::FontDefinitions> {
        let mut definitions = egui::FontDefinitions::default();
        if let Some(face) = &self.system_font {
            let name = "zeph-system-font";
            let mut font = egui::FontData::from_owned(load_indexed_font(&face.path, face.index)?);
            font.index = face.index;
            definitions.font_data.insert(name.into(), Arc::new(font));
            prioritize_font(&mut definitions, egui::FontFamily::Proportional, name);
        } else if let Some(path) = self.active_custom_font() {
            let name = "zeph-user-font";
            let font = egui::FontData::from_owned(load_font(path)?);
            definitions
                .font_data
                .insert(name.to_owned(), Arc::new(font));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                prioritize_font(&mut definitions, family, name);
            }
        } else if let Some(preset) = self.active_preset() {
            preset.configure(&mut definitions);
        }
        Ok(definitions)
    }
}

#[derive(Default)]
pub(super) struct FontEdit {
    committed: Option<PathBuf>,
    text: String,
    system: system_fonts::Picker,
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
        let mut focus_custom = false;
        ui.horizontal(|ui| {
            let font_label = "Editor font";
            ui.label(font_label);
            let active = candidate.active_preset();
            let label = candidate
                .system_font
                .as_ref()
                .map(Face::label)
                .unwrap_or_else(|| active.map_or("Custom font file", FontPreset::label).into());
            let choice = egui::ComboBox::from_id_salt("editor-font-choice")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for preset in FontPreset::ALL {
                        if ui
                            .selectable_label(active == Some(preset), preset.label())
                            .clicked()
                        {
                            candidate.select_preset(preset);
                        }
                    }
                    if ui
                        .selectable_label(
                            active.is_none() && candidate.system_font.is_none(),
                            "Custom font file…",
                        )
                        .clicked()
                    {
                        focus_custom = true;
                    }
                });
            ui.ctx().accesskit_node_builder(choice.response.id, |node| {
                node.set_label(font_label);
            });
        });
        let path_input = ui.add(
            egui::TextEdit::singleline(&mut self.text)
                .hint_text("Custom .ttf or .otf path")
                .desired_width(300.0)
                .char_limit(4096),
        );
        ui.ctx().accesskit_node_builder(path_input.id, |node| {
            node.set_label("Custom font file");
        });
        if focus_custom {
            path_input.request_focus();
        }
        let path = self.text.trim();
        let enter =
            path_input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui
            .add_enabled(!path.is_empty(), egui::Button::new("Apply custom font"))
            .clicked()
            || (enter && !path.is_empty())
        {
            candidate.font = Some(PathBuf::from(path));
            candidate.font_preset = None;
            candidate.system_font = None;
        }
        if let Some(face) = ui
            .collapsing("Installed editor fonts", |ui| {
                self.system.show(
                    ui,
                    candidate.system_font.as_ref(),
                    &candidate.recent_system_fonts,
                )
            })
            .body_returned
            .flatten()
        {
            candidate.select_system_font(face);
        }
        ui.collapsing("Bundled font licenses", |ui| {
            for &(name, license) in FONT_NOTICES {
                ui.collapsing(name, |ui| {
                    ui.label(license);
                });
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
        let system = settings
            .system_font
            .as_ref()
            .map(|face| (&face.path, face.index));
        let requested = egui::Id::new((
            settings.active_preset(),
            settings.active_custom_font(),
            system,
        ));
        if ctx.data(|data| data.get_temp::<egui::Id>(id)) == Some(requested) {
            return;
        }
        ctx.data_mut(|data| data.insert_temp(id, requested));
        let definitions = match settings.font_definitions() {
            Ok(definitions) => definitions,
            Err(error) => {
                self.error = Some(format!("Editor font: {error:#}"));
                egui::FontDefinitions::default()
            }
        };
        ctx.set_fonts(definitions);
    }
}

fn prioritize_font(definitions: &mut egui::FontDefinitions, family: egui::FontFamily, name: &str) {
    let order = definitions.families.entry(family).or_default();
    order.retain(|entry| entry != name);
    order.insert(0, name.to_owned());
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
    load_indexed_font(path, 0)
}

fn load_indexed_font(path: &Path, index: u32) -> Result<Vec<u8>> {
    let bytes = read_font_file(path)?;
    ab_glyph::FontRef::try_from_slice_and_index(&bytes, index).context("Invalid font face")?;
    Ok(bytes)
}

fn read_font_file(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_absolute(), "Choose an absolute font file path");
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
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_font_inputs_expose_accessible_names() {
        use egui::accesskit::Role;

        let context = egui::Context::default();
        context.enable_accesskit();
        let mut editor = FontEdit::default();
        let output = context.run_ui(Default::default(), |ui| {
            editor.show(ui, &Settings::default());
        });
        let tree = output.platform_output.accesskit_update.unwrap();
        for (role, label) in [
            (Role::ComboBox, "Editor font"),
            (Role::TextInput, "Custom font file"),
        ] {
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, node)| node.role() == role && node.label() == Some(label)),
                "missing accessible {label}"
            );
        }
    }

    #[test]
    fn bundled_faces_are_valid_and_keep_fallbacks() -> Result<()> {
        let defaults = egui::FontDefinitions::default();
        let proportional = egui::FontFamily::Proportional;
        let monospace = egui::FontFamily::Monospace;
        for (preset, name, mono) in [
            (FontPreset::UbuntuLight, "Ubuntu-Light", "Hack"),
            (
                FontPreset::AtkinsonHyperlegible,
                "Atkinson Hyperlegible",
                "Hack",
            ),
            (FontPreset::SourceSans3, "Source Sans 3", "Hack"),
            (FontPreset::Hack, "Hack", "Hack"),
            (
                FontPreset::JetBrainsMono,
                "JetBrains Mono",
                "JetBrains Mono",
            ),
        ] {
            let mut settings = Settings::default();
            settings.select_preset(preset);
            let definitions = settings.font_definitions()?;
            assert_eq!(definitions.families[&proportional][0], name);
            assert_eq!(definitions.families[&monospace][0], mono);
            ab_glyph::FontRef::try_from_slice(&definitions.font_data[name].font)?;
            assert!(
                defaults.families[&proportional]
                    .iter()
                    .all(|fallback| definitions.families[&proportional].contains(fallback))
            );
        }
        Ok(())
    }

    #[test]
    fn saved_custom_font_survives_switching_to_a_bundled_face() -> Result<()> {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/AtkinsonHyperlegible-Regular.ttf");
        let original: Settings = serde_json::from_value(serde_json::json!({
            "theme": "frost",
            "font": path,
        }))?;
        assert_eq!(original.active_custom_font(), Some(path.as_path()));
        assert_eq!(
            original.font_definitions()?.families[&egui::FontFamily::Proportional][0],
            "zeph-user-font"
        );
        let mut settings = original.clone();
        settings.select_preset(FontPreset::UbuntuLight);
        assert!(settings.active_custom_font().is_none());
        let mut reloaded: Settings = serde_json::from_slice(&serde_json::to_vec(&settings)?)?;
        assert_eq!(reloaded.active_preset(), Some(FontPreset::UbuntuLight));
        reloaded.font_preset = None;
        assert_eq!(reloaded, original);
        Ok(())
    }
}
