use eframe::egui;
use zeph_render::{PhysicsCollider, editing::EditCommand};

use super::{Editor, lighting::scene};

pub(super) const SET_PHYSICS_COLLIDER: &str = "set_physics_collider";

pub(super) struct ColliderDraft {
    body: usize,
    shape: PhysicsCollider,
}

impl Editor {
    pub(super) fn physics_collider_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene(&self.session, &self.selected) else {
            return;
        };
        let Some(physics) = scene.physics_hinges() else {
            return;
        };
        let body = self
            .collider_draft
            .for_scene(&self.selected)
            .map_or(0, |draft| draft.body.min(physics.body_count - 1));
        let draft = self
            .collider_draft
            .value(&self.selected, self.session.revision(), || ColliderDraft {
                body,
                shape: scene
                    .physics_collider(body)
                    .expect("physics scene has bodies"),
            });
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut apply = None;
        egui::CollapsingHeader::new("Physics colliders").show(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                let mut body = draft.body;
                egui::ComboBox::from_id_salt("collider_body")
                    .selected_text(format!("Body {body}"))
                    .show_ui(ui, |ui| {
                        for index in 0..physics.body_count {
                            ui.selectable_value(&mut body, index, format!("Body {index}"));
                        }
                    });
                let actual = scene
                    .physics_collider(body)
                    .expect("body selected from scene");
                if draft.body != body {
                    *draft = ColliderDraft {
                        body,
                        shape: actual,
                    };
                }
                edit_shape(ui, &mut draft.shape, physics.is_3d);
                if ui
                    .add_enabled(draft.shape != actual, egui::Button::new("Apply collider"))
                    .clicked()
                {
                    apply = Some((body, draft.shape));
                }
            });
        });
        if let Some((body, collider)) = apply {
            self.execute(EditCommand::SetPhysicsCollider {
                scene: self.selected.clone(),
                body,
                collider,
            });
        }
    }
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
                for (axis, value) in ["X ", "Y ", "Z "]
                    .into_iter()
                    .zip(&mut half_extents[..dimensions])
                {
                    dimension(ui, axis, value);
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
