use eframe::egui;
use zeph_render::{
    ConstraintMotion, MAX_PHYSICS_JOINTS, PhysicsConstraint, PhysicsConstraints,
    editing::{EditCommand, EditSession},
};

use super::{Editor, lighting::scene, physics_hinges::vector};

pub(super) const SET_PHYSICS_CONSTRAINTS: &str = "set_physics_constraints";

pub(super) fn active_constraints<'a>(
    session: &'a EditSession,
    id: &str,
) -> Option<PhysicsConstraints<'a>> {
    scene(session, id)?.physics_constraints()
}

impl Editor {
    pub(super) fn physics_constraint_settings(&mut self, ui: &mut egui::Ui) {
        let Some(current) = active_constraints(&self.session, &self.selected) else {
            return;
        };
        let draft = self
            .constraint_draft
            .value(&self.selected, self.session.revision(), || {
                current.constraints.to_vec()
            });
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut apply = None;
        egui::CollapsingHeader::new("Fixed and slider joints").show(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                edit_constraints(ui, &current, draft);
                if ui
                    .add_enabled(
                        draft.as_slice() != current.constraints,
                        egui::Button::new("Apply joints"),
                    )
                    .clicked()
                {
                    apply = Some(draft.clone());
                }
            });
        });
        if let Some(constraints) = apply {
            self.execute(EditCommand::SetPhysicsConstraints {
                scene: self.selected.clone(),
                constraints,
            });
        }
    }
}

fn edit_constraints(
    ui: &mut egui::Ui,
    current: &PhysicsConstraints<'_>,
    draft: &mut Vec<PhysicsConstraint>,
) {
    let dimensions = if current.is_3d { 3 } else { 2 };
    let mut remove = None;
    for (index, constraint) in draft.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.separator();
            edit_motion(ui, &mut constraint.motion);
            for (endpoint, label) in ["A", "B"].into_iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Body {label} index"));
                    ui.add(
                        egui::DragValue::new(&mut constraint.bodies[endpoint])
                            .range(0..=current.body_count - 1),
                    );
                });
                vector(
                    ui,
                    &format!("Local anchor {label}"),
                    &mut constraint.local_anchors[endpoint][..dimensions],
                );
                rotation(
                    ui,
                    label,
                    &mut constraint.local_euler_degrees[endpoint],
                    current.is_3d,
                );
            }
            ui.checkbox(&mut constraint.contacts_enabled, "Collide connected bodies");
            if ui.small_button("Remove joint").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        draft.remove(index);
    }
    if ui
        .add_enabled(
            current.body_count >= 2 && draft.len() + current.hinge_count < MAX_PHYSICS_JOINTS,
            egui::Button::new("Add joint"),
        )
        .clicked()
    {
        draft.push(PhysicsConstraint {
            bodies: [0, 1],
            local_anchors: [[0.0; 3]; 2],
            local_euler_degrees: [[0.0; 3]; 2],
            motion: ConstraintMotion::Fixed,
            contacts_enabled: false,
        });
    }
}

fn edit_motion(ui: &mut egui::Ui, motion: &mut ConstraintMotion) {
    let slider = matches!(motion, ConstraintMotion::Slider { .. });
    egui::ComboBox::from_id_salt("constraint_motion")
        .selected_text(if slider { "Slider" } else { "Fixed" })
        .show_ui(ui, |ui| {
            if ui.selectable_label(!slider, "Fixed").clicked() && slider {
                *motion = ConstraintMotion::Fixed;
            }
            if ui.selectable_label(slider, "Slider").clicked() && !slider {
                *motion = ConstraintMotion::Slider {
                    limits: Some([-1.0, 1.0]),
                };
            }
        });
    if let ConstraintMotion::Slider { limits } = motion {
        let mut enabled = limits.is_some();
        if ui.checkbox(&mut enabled, "Limit travel").changed() {
            *limits = enabled.then_some([-1.0, 1.0]);
        }
        if let Some(values) = limits {
            ui.horizontal_wrapped(|ui| {
                ui.label("Travel along local X");
                for (unit, value) in ["Min ", "Max "].into_iter().zip(values) {
                    ui.add(
                        egui::DragValue::new(value)
                            .prefix(unit)
                            .speed(0.01)
                            .range(-100.0..=100.0),
                    );
                }
            });
        }
    }
}

fn rotation(ui: &mut egui::Ui, endpoint: &str, angles: &mut [f32; 3], is_3d: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Rotation {endpoint} (degrees)"));
        let first = if is_3d { 0 } else { 2 };
        for (axis, angle) in ["X ", "Y ", "Z "].into_iter().zip(angles).skip(first) {
            ui.add(
                egui::DragValue::new(angle)
                    .prefix(axis)
                    .speed(1.0)
                    .range(-360.0..=360.0),
            );
        }
    });
}
