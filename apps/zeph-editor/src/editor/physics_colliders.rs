use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{ColliderFilter, CollisionLayer, PhysicsCollider, editing::EditCommand};

use super::{Editor, lighting::scene};

pub(super) const SET_PHYSICS_COLLIDER: &str = "set_physics_collider";
pub(super) const SET_COLLIDER_FILTER: &str = "set_collider_filter";

#[derive(Clone)]
pub(super) struct ColliderDraft {
    body: usize,
    shape: PhysicsCollider,
    filter: ColliderFilter,
}

impl Editor {
    pub(super) fn physics_collider_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene_data) = scene(&self.session, &self.selected) else {
            return;
        };
        let Some(physics) = scene_data.physics_hinges() else {
            return;
        };
        let layers = self.session.project().collision_layers();
        let body = self
            .collider_draft
            .for_scene(&self.selected)
            .map_or(0, |draft| draft.body.min(physics.body_count - 1));
        let draft = self
            .collider_draft
            .value(&self.selected, self.session.revision(), || ColliderDraft {
                body,
                shape: scene_data
                    .physics_collider(body)
                    .expect("physics scene has bodies"),
                filter: scene_data
                    .collider_filter(body)
                    .cloned()
                    .unwrap_or_default(),
            });
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut apply = None;
        egui::CollapsingHeader::new("Physics colliders").show(ui, |ui| {
            Self::collision_layer_settings_link(ui);
            ui.add_enabled_ui(editable, |ui| {
                let mut body = draft.body;
                egui::ComboBox::from_id_salt("collider_body")
                    .selected_text(format!("Body {body}"))
                    .show_ui(ui, |ui| {
                        for index in 0..physics.body_count {
                            ui.selectable_value(&mut body, index, format!("Body {index}"));
                        }
                    });
                let actual = scene_data
                    .physics_collider(body)
                    .expect("body selected from scene");
                let filter = scene_data
                    .collider_filter(body)
                    .cloned()
                    .unwrap_or_default();
                if draft.body != body {
                    *draft = ColliderDraft {
                        body,
                        shape: actual,
                        filter: filter.clone(),
                    };
                }
                edit_shape(ui, &mut draft.shape, physics.is_3d);
                if ui
                    .add_enabled(draft.shape != actual, egui::Button::new("Apply collider"))
                    .clicked()
                {
                    apply = Some(EditCommand::SetPhysicsCollider {
                        scene: self.selected.clone(),
                        body,
                        collider: draft.shape,
                    });
                }
                ui.separator();
                edit_filter(ui, layers, &mut draft.filter);
                if ui
                    .add_enabled(draft.filter != filter, egui::Button::new("Apply filter"))
                    .clicked()
                {
                    apply = Some(EditCommand::SetColliderFilter {
                        scene: self.selected.clone(),
                        body,
                        filter: draft.filter.clone(),
                    });
                }
            });
        });
        if let Some(command) = apply {
            let applying_filter = matches!(command, EditCommand::SetColliderFilter { .. });
            let mut pending = draft.clone();
            let revision = self.session.revision();
            self.execute(command);
            if self.session.revision() != revision
                && let Some(scene) = scene(&self.session, &self.selected)
            {
                if applying_filter {
                    pending.filter = scene
                        .collider_filter(pending.body)
                        .cloned()
                        .unwrap_or_default();
                }
                self.collider_draft
                    .value(&self.selected, self.session.revision(), || pending);
            }
        }
    }
}

fn edit_filter(ui: &mut egui::Ui, layers: &[CollisionLayer], filter: &mut ColliderFilter) {
    if layers.is_empty() {
        ui.weak("Define named layers in Project Settings → Collision Layers.");
    }
    edit_layer_selection(
        ui,
        "Membership",
        "Layers this collider belongs to.",
        layers,
        &mut filter.membership,
    );
    edit_layer_selection(
        ui,
        "Mask",
        "Layers this collider detects. Both colliders' masks must allow the pair.",
        layers,
        &mut filter.mask,
    );
    ui.checkbox(&mut filter.sensor, "Sensor")
        .on_hover_text("Detect overlaps without a physical collision response.");
}

pub(super) fn edit_layer_selection(
    ui: &mut egui::Ui,
    label: &str,
    help: &str,
    layers: &[CollisionLayer],
    selection: &mut Option<Vec<AssetId>>,
) {
    let layer_name = |id: &AssetId| {
        layers
            .iter()
            .find(|layer| &layer.id == id)
            .map(|layer| layer.name.as_str())
    };
    let summary = match selection.as_deref() {
        None => "All layers".to_owned(),
        Some([]) => "No layers".to_owned(),
        Some([first, remaining @ ..]) => {
            let name = layer_name(first).unwrap_or_else(|| first.as_str());
            let mut preview: String = name.chars().take(24).collect();
            if preview.len() != name.len() {
                preview.push('…');
            }
            if !remaining.is_empty() {
                use std::fmt::Write as _;
                let _ = write!(preview, " +{}", remaining.len());
            }
            preview
        }
    };
    let response = egui::CollapsingHeader::new(format!("{label}, {summary}"))
        .id_salt(label)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let all = selection.is_none();
                if ui
                    .selectable_label(all, "All layers")
                    .on_hover_text("Include every layer, including ones created later.")
                    .clicked()
                {
                    *selection = None;
                }
                if ui.selectable_label(!all, "Choose layers").clicked() && all {
                    *selection = Some(layers.iter().map(|layer| layer.id.clone()).collect());
                }
            });
            if let Some(ids) = selection {
                if ui
                    .add_enabled(
                        !ids.is_empty(),
                        egui::Button::new("Clear selection").small(),
                    )
                    .clicked()
                {
                    ids.clear();
                }
                for layer in layers {
                    ui.push_id(layer.id.as_str(), |ui| {
                        let mut selected = ids.contains(&layer.id);
                        if ui
                            .checkbox(&mut selected, &layer.name)
                            .on_hover_text(layer.id.as_str())
                            .changed()
                        {
                            if selected {
                                ids.push(layer.id.clone());
                            } else {
                                ids.retain(|id| id != &layer.id);
                            }
                        }
                    });
                }
            }
        });
    response.header_response.on_hover_ui(|ui| {
        ui.label(help);
        if let Some(ids) = selection.as_deref().filter(|ids| !ids.is_empty()) {
            for id in ids {
                ui.label(layer_name(id).unwrap_or_else(|| id.as_str()));
            }
        }
    });
}

fn edit_shape(ui: &mut egui::Ui, shape: &mut PhysicsCollider, is_3d: bool) {
    let kind = match shape {
        PhysicsCollider::Box { .. } => "Box",
        PhysicsCollider::Ball { .. } => "Ball",
        PhysicsCollider::Capsule { .. } => "Capsule",
        PhysicsCollider::Cylinder { .. } => "Cylinder",
    };
    let radius = 0.4;
    let half_height = 0.45;
    egui::ComboBox::from_id_salt("collider_shape")
        .selected_text(kind)
        .show_ui(ui, |ui| {
            for (name, value) in [
                (
                    "Box",
                    PhysicsCollider::Box {
                        half_extents: [0.4, 0.4, if is_3d { 0.4 } else { 0.0 }],
                    },
                ),
                ("Ball", PhysicsCollider::Ball { radius }),
                (
                    "Capsule",
                    PhysicsCollider::Capsule {
                        half_height,
                        radius,
                    },
                ),
                (
                    "Cylinder",
                    PhysicsCollider::Cylinder {
                        half_height,
                        radius,
                    },
                ),
            ] {
                if (is_3d || name != "Cylinder")
                    && ui.selectable_label(kind == name, name).clicked()
                    && kind != name
                {
                    *shape = value;
                }
            }
        });
    match shape {
        PhysicsCollider::Box { half_extents } => {
            ui.label("Half extents");
            ui.horizontal_wrapped(|ui| {
                let dimensions = if is_3d { 3 } else { 2 };
                for (axis, value) in ["X", "Y", "Z"]
                    .into_iter()
                    .zip(&mut half_extents[..dimensions])
                {
                    super::theme::axis_drag(
                        ui,
                        axis,
                        egui::DragValue::new(value).speed(0.01).range(0.01..=25.0),
                    );
                }
            });
        }
        PhysicsCollider::Ball { radius } => dimension(ui, "Radius ", radius),
        PhysicsCollider::Capsule {
            half_height,
            radius,
        } => {
            dimension(ui, "Half length between caps ", half_height);
            dimension(ui, "Radius ", radius);
        }
        PhysicsCollider::Cylinder {
            half_height,
            radius,
        } => {
            dimension(ui, "Half height ", half_height);
            dimension(ui, "Radius ", radius);
        }
    }
}

fn dimension(ui: &mut egui::Ui, label: &str, value: &mut f32) {
    ui.add(
        egui::DragValue::new(value)
            .prefix(label)
            .speed(0.01)
            .range(0.01..=25.0),
    );
}
