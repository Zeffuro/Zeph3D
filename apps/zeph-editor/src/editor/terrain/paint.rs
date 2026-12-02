use anyhow::Result;
use eframe::egui;
use zeph_render::{MAX_TERRAIN_LAYERS, TerrainLayer, TerrainSettings, editing::EditCommand};

use super::{AssetBrowser, AssetPicker, BrushMode, Editor, Tools, color_setting, scene_entities};
use crate::editor::{assets::BrowserKind, theme, workbench_inspector::property_row};

const LAYERS: [(&str, [f32; 3], f32); MAX_TERRAIN_LAYERS] = [
    ("Dirt", [0.41, 0.235, 0.11], 0.92),
    ("Grass", [0.15, 0.36, 0.12], 0.96),
    ("Stone", [0.34, 0.36, 0.39], 0.75),
    ("Sand", [0.58, 0.43, 0.27], 0.88),
];

impl Tools {
    pub(super) fn selected_layer(&self, terrain: &TerrainSettings) -> Option<usize> {
        Some(self.paint_layer.min(terrain.layers.len().checked_sub(1)?))
    }
}

impl Editor {
    pub(in crate::editor) fn set_terrain_paint(&mut self, enabled: bool) -> Result<()> {
        self.set_terrain_brush(enabled, None, None)?;
        if enabled {
            self.terrain_tools.mode = BrushMode::Paint;
        }
        Ok(())
    }

    pub(super) fn paint_controls(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(terrain) =
            scene_entities(&self.session, &self.selected).and_then(|scene| scene.terrain.as_ref())
        else {
            return false;
        };
        let tools = &mut self.terrain_tools;
        let selected = tools.selected_layer(terrain);
        if let Some(selected) = selected {
            tools.paint_layer = selected;
            egui::ComboBox::from_id_salt("terrain-paint-layer")
                .width(90.0)
                .truncate()
                .selected_text(&terrain.layers[selected].name)
                .show_ui(ui, |ui| {
                    for (index, layer) in terrain.layers.iter().enumerate() {
                        ui.selectable_value(&mut tools.paint_layer, index, &layer.name);
                    }
                })
                .response
                .on_hover_text("Terrain layer to paint");
            let mut erase = tools.opacity.is_sign_negative();
            if ui.checkbox(&mut erase, "Erase").changed() {
                tools.opacity = if erase {
                    -tools.opacity.abs()
                } else {
                    tools.opacity.abs()
                };
            }
            tools.brush_values(ui);
        }
        if add_button(ui, terrain.layers.len()) {
            let mut terrain = terrain.clone();
            tools.paint_layer = terrain.layers.len();
            add_layer(&mut terrain);
            self.execute(EditCommand::SetTerrain {
                scene: self.selected.clone(),
                terrain: Some(terrain),
            });
        }
        selected.is_some()
    }
}

pub(super) fn layer_settings(
    ui: &mut egui::Ui,
    draft: &mut TerrainSettings,
    assets: &AssetBrowser,
    picker: &mut AssetPicker,
    show_preview: bool,
) {
    egui::CollapsingHeader::new("Paint layers").show(ui, |ui| {
        let mut remove = None;
        for (index, layer) in draft.layers.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                egui::CollapsingHeader::new(&layer.name)
                    .id_salt("terrain-layer")
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Name");
                            ui.text_edit_singleline(&mut layer.name);
                            ui.label("Color");
                            color_setting(ui, &mut layer.color);
                            ui.label("Roughness");
                            ui.add(
                                egui::DragValue::new(&mut layer.roughness)
                                    .range(0.0..=1.0)
                                    .speed(0.01),
                            );
                            if ui.small_button("Remove layer").clicked() {
                                remove = Some(index);
                            }
                        });
                        layer_texture(ui, layer, assets, picker, show_preview);
                    });
            });
        }
        if let Some(index) = remove {
            draft.layers.remove(index);
        }
        if add_button(ui, draft.layers.len()) {
            add_layer(draft);
        }
    });
}

fn layer_texture(
    ui: &mut egui::Ui,
    layer: &mut TerrainLayer,
    assets: &AssetBrowser,
    picker: &mut AssetPicker,
    show_preview: bool,
) {
    let active = layer.base_color_texture.as_ref();
    let dropped = show_preview
        .then(|| assets.visual_thumbnail(ui, active, active.map(|_| BrowserKind::Texture)))
        .and_then(|preview| assets.drop_texture_on(ui, &preview));
    let selection = property_row(ui, "Base color texture", |ui, row| {
        let menu = egui::ComboBox::from_id_salt("terrain-texture")
            .selected_text(active.map_or("None", |id| id.as_str()))
            .width(ui.available_width())
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                ui.set_min_width(220.0);
                if ui.selectable_label(active.is_none(), "None").clicked() {
                    return Some(None);
                }
                picker
                    .choose(ui, assets.textures(), active, "cooked textures")
                    .map(Some)
            });
        let field = menu
            .response
            .labelled_by(row)
            .on_hover_text("Choose or drop an sRGB color texture from Assets");
        menu.inner
            .flatten()
            .or_else(|| assets.drop_texture_on(ui, &field).map(Some))
    });
    if let Some(texture) = selection.or_else(|| dropped.map(Some)) {
        layer.base_color_texture = texture;
    }
    if layer.base_color_texture.is_some() {
        property_row(ui, "Tile size", |ui, label| {
            ui.horizontal_wrapped(|ui| {
                for (axis, value) in ["X", "Z"].into_iter().zip(&mut layer.tile_size) {
                    theme::axis_drag(
                        ui,
                        axis,
                        egui::DragValue::new(value)
                            .range(0.001..=f32::MAX)
                            .clamp_existing_to_range(false)
                            .speed(0.05)
                            .suffix(" m"),
                    )
                    .labelled_by(label)
                    .on_hover_text("World distance covered by one texture repeat");
                }
            });
        });
    }
}

fn add_button(ui: &mut egui::Ui, count: usize) -> bool {
    ui.add_enabled(count < MAX_TERRAIN_LAYERS, egui::Button::new("Add layer"))
        .on_disabled_hover_text("This terrain can have up to four paint layers.")
        .clicked()
}

fn add_layer(terrain: &mut TerrainSettings) {
    let (name, color, roughness) = LAYERS[terrain.layers.len()];
    terrain.layers.push(TerrainLayer::new(
        name.into(),
        color,
        roughness,
        terrain.heights.len(),
    ));
}
