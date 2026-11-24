use std::{collections::HashSet, sync::Arc};

use eframe::egui;
use zeph_asset::AssetId;

use crate::editor::assets::AssetPicker;

use super::super::SelectionView;

pub(super) enum ReferenceSource<'a> {
    Asset {
        namespace: &'static str,
        meshes: &'a Arc<[AssetId]>,
    },
    Entity(&'a SelectionView<'a>),
}

#[derive(Default)]
pub(super) struct ReferencePicker {
    mesh_picker: AssetPicker,
    indexed_meshes: Arc<[AssetId]>,
    mesh_catalog: Arc<[AssetId]>,
    entity_query: String,
}

impl ReferencePicker {
    pub(super) fn choose(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        active: Option<&str>,
        source: ReferenceSource<'_>,
    ) -> Option<String> {
        let enabled = ui.is_enabled();
        egui::ComboBox::from_id_salt("reference")
            .selected_text(label)
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                if !enabled {
                    ui.close();
                    return None;
                }
                match source {
                    ReferenceSource::Asset {
                        namespace: "mesh",
                        meshes,
                    } => self.choose_mesh(ui, meshes, active),
                    ReferenceSource::Asset { .. } => {
                        ui.weak("No assets available for this field");
                        None
                    }
                    ReferenceSource::Entity(selection) => self.choose_entity(ui, selection, active),
                }
            })
            .inner
            .flatten()
    }

    fn choose_mesh(
        &mut self,
        ui: &mut egui::Ui,
        meshes: &Arc<[AssetId]>,
        active: Option<&str>,
    ) -> Option<String> {
        if !Arc::ptr_eq(&self.indexed_meshes, meshes) {
            self.indexed_meshes = Arc::clone(meshes);
            let is_mesh_id = |id: &AssetId| id.as_str().starts_with("mesh/");
            self.mesh_catalog = if meshes.iter().all(is_mesh_id) {
                Arc::clone(meshes)
            } else {
                meshes.iter().filter(|id| is_mesh_id(id)).cloned().collect()
            };
        }
        let active = active.and_then(|id| AssetId::parse(id).ok());
        self.mesh_picker
            .choose(ui, &self.mesh_catalog, active.as_ref(), "cooked meshes")
            .map(String::from)
    }

    fn choose_entity(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        active: Option<&str>,
    ) -> Option<String> {
        let query_changed = ui
            .add(
                egui::TextEdit::singleline(&mut self.entity_query)
                    .hint_text("Search scene entities")
                    .char_limit(128),
            )
            .changed();
        let query = self.entity_query.trim().to_ascii_lowercase();
        let excluded: HashSet<_> = selection
            .entities
            .iter()
            .map(|entity| entity.id.as_str())
            .collect();
        let candidates: Vec<_> = selection
            .authored
            .entities
            .iter()
            .filter(|entity| {
                !excluded.contains(entity.id.as_str())
                    && (query.is_empty()
                        || entity.id.to_ascii_lowercase().contains(&query)
                        || entity.name.to_ascii_lowercase().contains(&query))
            })
            .collect();
        if candidates.is_empty() {
            ui.weak("No matching scene entities");
            return None;
        }
        let mut chosen = None;
        let row_height = ui.spacing().interact_size.y;
        let mut rows = egui::ScrollArea::vertical()
            .max_height(180.0)
            .animated(false);
        if query_changed {
            rows = rows.vertical_scroll_offset(0.0);
        }
        rows.show_rows(ui, row_height, candidates.len(), |ui, visible| {
            for entity in &candidates[visible] {
                let id = entity.id.as_str();
                let label = format!("{} · {id}", entity.name);
                let current = active == Some(id);
                if ui
                    .add_sized(
                        [ui.available_width(), row_height],
                        egui::Button::selectable(current, &label).truncate(),
                    )
                    .on_hover_text(&label)
                    .clicked()
                {
                    ui.close();
                    chosen = (!current).then(|| id.to_owned());
                }
            }
        });
        chosen
    }
}
