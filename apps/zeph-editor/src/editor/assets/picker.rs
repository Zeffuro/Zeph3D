use std::{path::Path, sync::Arc};

use eframe::egui;
use zeph_asset::{Asset, AssetId, Texture, read_file};

use super::{AssetBrowser, BrowserKind, DraggedAsset, jobs};

impl AssetBrowser {
    pub fn drop_texture_on(&self, ui: &egui::Ui, response: &egui::Response) -> Option<AssetId> {
        AssetPicker::drop_on(ui, response, Some(&self.root), |drop| {
            self.is_current_texture(drop)
        })
    }

    pub fn hovered_texture_on(&self, response: &egui::Response) -> Option<Arc<DraggedAsset>> {
        AssetPicker::matching_payload(response, Some(&self.root), |drop| {
            self.is_current_texture(drop)
        })
    }

    fn is_current_texture(&self, asset: &DraggedAsset) -> bool {
        asset.kind == BrowserKind::Texture && self.textures().binary_search(&asset.id).is_ok()
    }

    pub fn texture_dimensions(&self, id: &AssetId) -> Option<[u32; 2]> {
        let file = &self.index.files[self.index.cooked_row(id)?];
        let path = jobs::project_root(&self.root).ok()?.join(&file.path);
        jobs::check_regular(&path).ok()?;
        let bytes = read_file(&path).ok()?;
        let asset = Asset::decode(&bytes).ok()?;
        if &asset.id != id || Some(asset.hash) != file.hash {
            return None;
        }
        Some(Texture::decode(&asset).ok()?.dimensions())
    }
}

#[derive(Clone, Default)]
pub(in crate::editor) struct AssetPicker {
    query: String,
    catalog: Arc<[AssetId]>,
    matches: Vec<usize>,
}

impl AssetPicker {
    pub fn drop_on(
        ui: &egui::Ui,
        response: &egui::Response,
        project: Option<&Path>,
        accepts: impl FnOnce(&DraggedAsset) -> bool,
    ) -> Option<AssetId> {
        Self::drop_payload_on(ui, response, project, accepts).map(|payload| payload.id.clone())
    }

    pub fn drop_payload_on(
        ui: &egui::Ui,
        response: &egui::Response,
        project: Option<&Path>,
        accepts: impl FnOnce(&DraggedAsset) -> bool,
    ) -> Option<Arc<DraggedAsset>> {
        Self::matching_payload(response, project, accepts)?;
        ui.painter().rect_stroke(
            response.rect,
            ui.visuals().widgets.active.corner_radius,
            egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
        response.dnd_release_payload::<DraggedAsset>()
    }

    fn matching_payload(
        response: &egui::Response,
        project: Option<&Path>,
        accepts: impl FnOnce(&DraggedAsset) -> bool,
    ) -> Option<Arc<DraggedAsset>> {
        if !response.enabled() {
            return None;
        }
        let payload = response.dnd_hover_payload::<DraggedAsset>()?;
        (project == Some(payload.project_root.as_path()) && accepts(&payload)).then_some(payload)
    }

    pub fn choose(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Arc<[AssetId]>,
        active: Option<&AssetId>,
        kind: &'static str,
    ) -> Option<AssetId> {
        let selected = self.select(ui, catalog, active, kind)?;
        ui.close();
        (Some(&selected) != active).then_some(selected)
    }

    pub fn select(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Arc<[AssetId]>,
        active: Option<&AssetId>,
        kind: &'static str,
    ) -> Option<AssetId> {
        ui.separator();
        let query_changed = ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(format!("Search {kind}"))
                    .char_limit(128),
            )
            .changed();
        let refresh = query_changed || !Arc::ptr_eq(&self.catalog, catalog);
        let filtered = !self.query.trim().is_empty();
        if refresh {
            self.catalog = Arc::clone(catalog);
            self.matches.clear();
            if filtered {
                let query = self.query.trim().to_ascii_lowercase();
                self.matches.extend(
                    catalog
                        .iter()
                        .enumerate()
                        .filter_map(|(index, id)| id.as_str().contains(&query).then_some(index)),
                );
            }
        }
        let count = if filtered {
            self.matches.len()
        } else {
            catalog.len()
        };
        if count == 0 {
            ui.weak(if catalog.is_empty() {
                format!("No {kind} available")
            } else {
                format!("No matching {kind}")
            });
            return None;
        }
        let mut selected = None;
        let row_height = ui.spacing().interact_size.y;
        let mut rows = egui::ScrollArea::vertical()
            .id_salt(("cooked-asset-rows", kind))
            .max_height(180.0)
            .animated(false);
        if refresh {
            rows = rows.vertical_scroll_offset(0.0);
        }
        rows.show_rows(ui, row_height, count, |ui, visible| {
            for index in visible {
                let asset = &catalog[if filtered { self.matches[index] } else { index }];
                let response = ui
                    .add_sized(
                        [ui.available_width(), row_height],
                        egui::Button::selectable(Some(asset) == active, asset.as_str()).truncate(),
                    )
                    .on_hover_text(asset.as_str());
                if response.clicked() {
                    selected = Some(asset);
                }
            }
        });
        selected.cloned()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn asset_field_accepts_only_matching_project_and_asset_type() -> anyhow::Result<()> {
        let context = egui::Context::default();
        let mut position = egui::Pos2::ZERO;
        let mut draw = |events| {
            let mut selected = None;
            let _ = context.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let field = ui.button("Mesh");
                        position = field.rect.center();
                        selected =
                            AssetPicker::drop_on(ui, &field, Some(Path::new("game")), |asset| {
                                asset.kind == BrowserKind::Mesh
                            });
                    });
                },
            );
            (position, selected)
        };
        let (position, _) = draw(Vec::new());
        draw(vec![egui::Event::PointerMoved(position)]);
        let id = AssetId::parse("mesh/crate")?;
        for (root, kind, expected) in [
            ("other", BrowserKind::Mesh, None),
            ("game", BrowserKind::Texture, None),
            ("game", BrowserKind::Mesh, Some(id.clone())),
        ] {
            let button = |pressed| egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(vec![button(true)]);
            egui::DragAndDrop::set_payload(
                &context,
                DraggedAsset {
                    id: id.clone(),
                    kind,
                    project_root: PathBuf::from(root),
                },
            );
            let (_, selected) = draw(vec![button(false)]);
            assert_eq!(selected, expected);
        }
        Ok(())
    }
}
