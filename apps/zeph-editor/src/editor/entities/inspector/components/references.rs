use std::{collections::HashSet, path::Path, sync::Arc};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Entity, PrefabLibrary, script_properties::ScriptAssetKind};

use crate::editor::{
    assets::{AssetBrowser, AssetPicker, BrowserKind},
    entities::DraggedEntity,
    prefabs::DraggedPrefab,
    theme,
};

use super::super::SelectionView;

#[derive(Clone, Copy)]
pub(super) enum ReferenceSource<'a> {
    Mesh(&'a Arc<[AssetId]>),
    Catalog(&'a Arc<[AssetId]>, BrowserKind),
    UnavailableAsset,
    Entity(&'a SelectionView<'a>),
}

#[derive(Default)]
pub(super) struct ReferencePicker {
    mesh_picker: AssetPicker,
    script_picker: AssetPicker,
    script_asset_picker: AssetPicker,
    indexed_meshes: Arc<[AssetId]>,
    mesh_catalog: Arc<[AssetId]>,
    entity_query: String,
    prefab_query: String,
}

impl ReferencePicker {
    pub(super) fn choose(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        active: Option<&str>,
        source: ReferenceSource<'_>,
        project: Option<&Path>,
        field_label: Option<egui::Id>,
    ) -> Option<String> {
        let enabled = ui.is_enabled();
        let field = combo(ui, label, field_label.is_some()).show_ui(ui, |ui| {
            if !enabled {
                ui.close();
                return None;
            }
            match source {
                ReferenceSource::Mesh(meshes) => self.choose_mesh(ui, meshes, active),
                ReferenceSource::Catalog(ids, kind) => {
                    let active = active.and_then(|id| AssetId::parse(id).ok());
                    self.script_picker
                        .choose(ui, ids, active.as_ref(), kind.label())
                        .map(String::from)
                }
                ReferenceSource::UnavailableAsset => {
                    ui.weak("No assets available for this field");
                    None
                }
                ReferenceSource::Entity(selection) => {
                    let excluded: HashSet<_> = selection
                        .entities
                        .iter()
                        .map(|entity| entity.id.as_str())
                        .collect();
                    self.choose_entity(ui, &selection.authored.entities, active, |entity| {
                        !excluded.contains(entity.id.as_str())
                    })
                }
            }
        });
        let mut response = field.response;
        if let Some(field_label) = field_label {
            response = response.labelled_by(field_label).on_hover_text(label);
        }
        let dropped = AssetPicker::drop_on(ui, &response, project, |drop| {
            Some(drop.id.as_str()) != active
                && match source {
                    ReferenceSource::Mesh(ids) => {
                        drop.kind == BrowserKind::Mesh && ids.contains(&drop.id)
                    }
                    ReferenceSource::Catalog(ids, kind) => {
                        drop.kind == kind && ids.contains(&drop.id)
                    }
                    _ => false,
                }
        });
        dropped.map(String::from).or_else(|| field.inner.flatten())
    }

    pub(super) fn script_entity(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        (active, mixed): (Option<&str>, bool),
        field_label: egui::Id,
    ) -> Option<Option<String>> {
        let entities = &selection.authored.entities;
        let active = active.filter(|_| !mixed);
        let current = active.and_then(|id| selection.entity(id));
        let label = match (current, active) {
            (Some(entity), _) => entity_label(entity),
            (None, Some(id)) => format!("Missing ({id})"),
            (None, None) if mixed => "Mixed".to_owned(),
            (None, None) => "Unset".to_owned(),
        };
        let mut text = egui::RichText::new(&label);
        if current.is_none() && active.is_some() {
            text = text.color(ui.visuals().warn_fg_color);
        }
        let enabled = ui.is_enabled();
        let field = combo(ui, text, true).show_ui(ui, |ui| {
            if !enabled {
                ui.close();
                return None;
            }
            if ui
                .selectable_label(!mixed && active.is_none(), "Unset")
                .clicked()
            {
                ui.close();
                return (mixed || active.is_some()).then_some(None);
            }
            self.choose_entity(ui, entities, active, |_| true).map(Some)
        });
        let response = field
            .response
            .labelled_by(field_label)
            .on_hover_text(&label);
        if response.enabled()
            && let Some(target) = response.dnd_hover_payload::<DraggedEntity>()
            && Arc::ptr_eq(&target.scope, &selection.entity_drag_scope)
            && target.scene == selection.scene
            && active != Some(target.id.as_str())
            && selection.entity(&target.id).is_some()
        {
            ui.painter().rect_stroke(
                response.rect,
                ui.visuals().widgets.active.corner_radius,
                egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
                egui::StrokeKind::Inside,
            );
            if response.dnd_release_payload::<DraggedEntity>().is_some() {
                return Some(Some(target.id.clone()));
            }
        }
        field.inner.flatten()
    }

    pub(super) fn script_prefab(
        &mut self,
        ui: &mut egui::Ui,
        prefabs: &PrefabLibrary,
        project: Option<&Path>,
        (active, mixed): (Option<&str>, bool),
        field_label: egui::Id,
    ) -> Option<Option<String>> {
        let active = active.filter(|_| !mixed);
        let label = active.unwrap_or(if mixed { "Mixed" } else { "Unset" });
        let enabled = ui.is_enabled();
        let field = combo(ui, label, true).show_ui(ui, |ui| {
            if !enabled {
                ui.close();
                return None;
            }
            if ui
                .selectable_label(!mixed && active.is_none(), "Unset")
                .clicked()
            {
                ui.close();
                return (mixed || active.is_some()).then_some(None);
            }
            if prefabs.is_empty() {
                ui.weak("Capture a prefab from the Hierarchy first.");
                return None;
            }
            const SEARCH: &str = "Find prefab";
            let search =
                ui.add(egui::TextEdit::singleline(&mut self.prefab_query).hint_text(SEARCH));
            theme::accessible_text_edit(search, SEARCH, &mut self.prefab_query, usize::MAX);
            let query = self.prefab_query.trim().to_ascii_lowercase();
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    for id in prefabs.keys().filter(|id| id.contains(query.as_str())) {
                        if ui
                            .selectable_label(active == Some(id.as_str()), id)
                            .clicked()
                        {
                            ui.close();
                            return (active != Some(id.as_str())).then(|| Some(id.clone()));
                        }
                    }
                    None
                })
                .inner
        });
        let response = field.response.labelled_by(field_label).on_hover_text(label);
        if response.enabled()
            && let Some(prefab) = response.dnd_hover_payload::<DraggedPrefab>()
            && Some(prefab.project_root.as_path()) == project
            && active != Some(prefab.id.as_str())
            && prefabs.contains_key(&prefab.id)
        {
            ui.painter().rect_stroke(
                response.rect,
                ui.visuals().widgets.active.corner_radius,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
            if response.dnd_release_payload::<DraggedPrefab>().is_some() {
                return Some(Some(prefab.id.clone()));
            }
        }
        field.inner.flatten()
    }

    pub(super) fn script_asset(
        &mut self,
        ui: &mut egui::Ui,
        assets: &AssetBrowser,
        project: Option<&Path>,
        kind: ScriptAssetKind,
        (active, mixed): (Option<&AssetId>, bool),
        field_label: egui::Id,
    ) -> Option<Option<AssetId>> {
        let catalog = assets.script_reference_assets(kind);
        let browser_kind = BrowserKind::from(kind);
        let active = active.filter(|_| !mixed);
        let (label, missing) = match active {
            Some(id) if catalog.binary_search(id).is_err() => (format!("Missing ({id})"), true),
            Some(id) => (id.as_str().to_owned(), false),
            None => (if mixed { "Mixed" } else { "Unset" }.to_owned(), false),
        };
        let mut text = egui::RichText::new(&label);
        if missing {
            text = text.color(ui.visuals().warn_fg_color);
        }
        let enabled = ui.is_enabled();
        let field = combo(ui, text, true).show_ui(ui, |ui| {
            if !enabled {
                ui.close();
                return None;
            }
            if ui
                .selectable_label(!mixed && active.is_none(), "Unset")
                .clicked()
            {
                ui.close();
                return (mixed || active.is_some()).then_some(None);
            }
            let search = match kind {
                ScriptAssetKind::Mesh => "meshes",
                ScriptAssetKind::Texture => "textures",
                ScriptAssetKind::Animation => "animations",
                ScriptAssetKind::Environment => "HDR environments",
                ScriptAssetKind::Font => "fonts",
                ScriptAssetKind::Audio => "audio assets",
            };
            self.script_asset_picker
                .choose(ui, catalog, active, search)
                .map(Some)
        });
        let response = field
            .response
            .labelled_by(field_label)
            .on_hover_text(&label);
        let dropped = AssetPicker::drop_on(ui, &response, project, |drop| {
            drop.kind == browser_kind
                && Some(&drop.id) != active
                && catalog.binary_search(&drop.id).is_ok()
        });
        dropped.map(Some).or_else(|| field.inner.flatten())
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
        entities: &[Entity],
        active: Option<&str>,
        eligible: impl Fn(&Entity) -> bool,
    ) -> Option<String> {
        const SEARCH: &str = "Search scene entities";
        const SEARCH_LIMIT: usize = 128;
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.entity_query)
                .hint_text(SEARCH)
                .char_limit(SEARCH_LIMIT),
        );
        let query_changed =
            theme::accessible_text_edit(search, SEARCH, &mut self.entity_query, SEARCH_LIMIT)
                .changed();
        let query = self.entity_query.trim().to_ascii_lowercase();
        let candidates: Vec<_> = entities
            .iter()
            .filter(|entity| {
                eligible(entity)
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
                let label = entity_label(entity);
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

fn combo(ui: &egui::Ui, label: impl Into<egui::WidgetText>, fill: bool) -> egui::ComboBox {
    let combo = egui::ComboBox::from_id_salt("reference")
        .selected_text(label)
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if fill {
        combo.width(ui.available_width())
    } else {
        combo
    }
}

fn entity_label(entity: &Entity) -> String {
    format!("{} ({})", entity.name, entity.id)
}
