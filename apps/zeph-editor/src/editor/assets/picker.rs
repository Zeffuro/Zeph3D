use std::sync::Arc;

use eframe::egui;
use zeph_asset::AssetId;

#[derive(Default)]
pub(in crate::editor) struct AssetPicker {
    query: String,
    catalog: Arc<[AssetId]>,
    matches: Vec<usize>,
}

impl AssetPicker {
    pub fn choose(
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
        if let Some(asset) = selected {
            ui.close();
            return (Some(asset) != active).then(|| asset.clone());
        }
        None
    }
}
