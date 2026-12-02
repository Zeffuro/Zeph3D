use std::{collections::VecDeque, path::Path, time::Duration};

use eframe::egui;
use zeph_asset::{AssetId, ContentHash, ImportedAlphaMode};

use super::{Key, Material, MeshPreview};
use crate::editor::assets::{
    AssetBrowser, BrowserKind, ThumbnailEntry, index::DependencyState, thumbnail_texture,
    view::path_label,
};

struct TextureRow<'a> {
    number: usize,
    path: &'a Path,
    hash: Option<ContentHash>,
    preview_failed: bool,
}

impl AssetBrowser {
    pub(in crate::editor::assets) fn show_mesh_preview(
        &mut self,
        ui: &mut egui::Ui,
        number: usize,
    ) -> Option<usize> {
        let file = &self.index.files[number];
        self.mesh_preview.needs_thumbnail = false;
        ui.label(path_label(&file.path));
        if self.mesh_preview.awaiting_index {
            if self.is_busy() {
                ui.weak("Updating preview after the asset change");
            } else {
                ui.weak("Refresh Assets to update the preview.");
            }
            return None;
        }
        let hash = file.hash.expect("model preview requires an indexed hash");
        let key = Key {
            path: file.path.clone(),
            hash,
            preview_hash: self.model_preview_hash(number, hash),
        };
        let sources = self.model_map_sources(number);
        let Some(result) = self
            .mesh_preview
            .get(&self.root, key, self.scan_generation, sources)
        else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Loading model preview");
            });
            ui.ctx().request_repaint_after(Duration::from_millis(50));
            return None;
        };
        let preview = match result {
            Ok(preview) => preview,
            Err(error) => {
                ui.colored_label(ui.visuals().warn_fg_color, "Model preview unavailable")
                    .on_hover_text(format!("{error:#}"));
                return None;
            }
        };

        let thumbnails = self.thumbnails.get_mut();
        let grid_thumbnails = self.grid_thumbnails.get_mut();
        let (reveal, load) = preview.show(ui, &file.path, thumbnails, |id| {
            let (state, target) = self.index.cooked_dependency(number, id)?;
            let texture = target.and_then(|number| {
                let file = &self.index.files[number];
                (file.kind == BrowserKind::Texture).then_some(TextureRow {
                    number,
                    path: &file.path,
                    hash: file.hash,
                    preview_failed: file
                        .hash
                        .is_some_and(|hash| grid_thumbnails.failed(&file.path, hash)),
                })
            });
            let state = if target.is_some() && texture.is_none() {
                DependencyState::Invalid
            } else {
                state
            };
            Some((state, texture))
        });
        if let Some(row) = load
            .into_iter()
            .find(|&row| self.grid_thumbnail_missing(row))
        {
            self.mesh_preview.needs_thumbnail = true;
            self.start_grid_thumbnail(row);
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        reveal
    }
}

impl MeshPreview {
    fn show<'a>(
        &mut self,
        ui: &mut egui::Ui,
        path: &Path,
        thumbnails: &mut VecDeque<ThumbnailEntry>,
        resolve: impl Fn(&AssetId) -> Option<(DependencyState, Option<TextureRow<'a>>)>,
    ) -> (Option<usize>, Vec<usize>) {
        if ui.available_width() >= 285.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(115.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_max_width(115.0);
                        self.show_geometry(ui);
                    },
                );
                ui.vertical(|ui| self.show_material(ui, path));
            });
        } else {
            self.show_geometry(ui);
            self.show_material(ui, path);
        }
        let Some(material) = self.materials.get(self.selected_slot) else {
            return (None, Vec::new());
        };
        let definition = &material.definition;
        ui.separator();

        let mut reveal = None;
        let mut load = Vec::new();
        let mut has_texture = false;
        for ((_, id, srgb), label) in definition.texture_roles().into_iter().zip([
            "Base color",
            "Metallic / roughness",
            "Normal",
            "Occlusion",
            "Emissive",
        ]) {
            let Some(id) = id else { continue };
            has_texture = true;
            if let Some(picture) = self.embedded.get_mut(id) {
                ui.horizontal(|ui| {
                    let source = picture
                        .as_mut()
                        .map(|picture| picture.source(ui, "embedded material texture"));
                    show_image(ui, source);
                    ui.label(label);
                    ui.weak("Embedded").on_hover_text(id.as_str());
                });
                continue;
            }
            let Some((mut state, target)) = resolve(id) else {
                ui.horizontal(|ui| {
                    show_image(ui, None);
                    ui.label(label);
                    ui.weak("Unavailable").on_hover_text(id.as_str());
                });
                continue;
            };
            ui.horizontal(|ui| {
                let mismatched_color_space = state == DependencyState::Current
                    && target.as_ref().is_some_and(|texture| {
                        thumbnails.iter().any(|entry| {
                            entry.thumbnail.path == texture.path
                                && Some(entry.thumbnail.hash) == texture.hash
                                && entry.thumbnail.srgb != srgb
                        })
                    });
                if mismatched_color_space {
                    state = DependencyState::Invalid;
                }
                if let Some(TextureRow {
                    number,
                    path,
                    hash,
                    preview_failed,
                }) = target
                {
                    let source = if state == DependencyState::Current {
                        let source =
                            hash.and_then(|hash| thumbnail_texture(ui, thumbnails, path, hash));
                        if source.is_none() {
                            load.push(number);
                        }
                        source
                    } else {
                        None
                    };
                    show_image(ui, source);
                    if ui.link(label).on_hover_text(path_label(path)).clicked() {
                        reveal = Some(number);
                    }
                    if state == DependencyState::Current && preview_failed {
                        ui.weak("Preview unavailable");
                    }
                } else {
                    show_image(ui, None);
                    ui.label(label).on_hover_text(id.as_str());
                }
                if state != DependencyState::Current {
                    let label = ui.colored_label(ui.visuals().warn_fg_color, state.label());
                    if mismatched_color_space {
                        label.on_hover_text(if srgb {
                            "This map requires sRGB texture data."
                        } else {
                            "This map requires linear texture data."
                        });
                    }
                }
            });
        }
        if !has_texture {
            ui.weak("No texture maps");
        }
        (reveal, load)
    }

    fn show_geometry(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Geometry");
            ui.weak(section_count(self.sections));
        });
        if let Some(geometry) = &mut self.geometry {
            let (id, size) = geometry.source(ui, "mesh geometry preview");
            ui.add(egui::Image::new((id, size)).max_size(egui::vec2(104.0, 104.0)));
        } else {
            ui.add(egui::Label::new(egui::RichText::new("Preview unavailable").weak()).wrap());
        }
    }

    fn show_material(&mut self, ui: &mut egui::Ui, path: &Path) {
        ui.strong("Materials");
        if self.materials.is_empty() {
            ui.weak("No imported material slots");
            return;
        }
        egui::ComboBox::from_id_salt(("mesh-material", path))
            .selected_text(material_name(
                &self.materials[self.selected_slot],
                self.selected_slot,
            ))
            .width(ui.available_width().min(200.0))
            .truncate()
            .show_ui(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                for (slot, material) in self.materials.iter().enumerate() {
                    ui.selectable_value(
                        &mut self.selected_slot,
                        slot,
                        material_name(material, slot),
                    );
                }
            });
        let material = &self.materials[self.selected_slot];
        let definition = &material.definition;
        ui.horizontal_wrapped(|ui| {
            ui.weak(section_count(material.sections));
            let alpha = match definition.alpha_mode {
                ImportedAlphaMode::Opaque => "Opaque".to_owned(),
                ImportedAlphaMode::Mask => format!("Alpha cutoff {:.2}", definition.alpha_cutoff),
                ImportedAlphaMode::Blend => "Alpha blend".to_owned(),
            };
            ui.weak(alpha);
        });
        if self.default_sections != 0 {
            ui.weak(format!(
                "Default material · {}",
                section_count(self.default_sections)
            ));
        }
        ui.horizontal(|ui| {
            let [r, g, b, a] = definition.base_color;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(18.0, 14.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 2.0, egui::Rgba::from_rgba_unmultiplied(r, g, b, a));
            response.on_hover_text("Base color factor");
            ui.weak("Base tint");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Metallic {:.2}", definition.metallic));
            ui.label(format!("Roughness {:.2}", definition.roughness));
        });
    }
}

fn section_count(count: usize) -> String {
    let noun = if count == 1 { "section" } else { "sections" };
    format!("{count} {noun}")
}

fn material_name(material: &Material, slot: usize) -> String {
    let slot = slot + 1;
    match material.definition.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => format!("{slot} · {name}"),
        _ => format!("Material {slot}"),
    }
}

fn show_image(ui: &mut egui::Ui, source: Option<(egui::TextureId, egui::Vec2)>) {
    let frame = egui::vec2(30.0, 30.0);
    let (rect, _) = ui.allocate_exact_size(frame, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 3.0, ui.visuals().faint_bg_color);
    if let Some((id, size)) = source {
        let scale = (frame.x / size.x).min(frame.y / size.y);
        ui.painter().image(
            id,
            egui::Rect::from_center_size(rect.center(), size * scale),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
}
