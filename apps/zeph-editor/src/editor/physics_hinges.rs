use eframe::egui;
use zeph_render::{
    MAX_PHYSICS_HINGES, PhysicsHinge, PhysicsHinges,
    editing::{EditCommand, EditSession},
};

use super::Editor;

pub(super) const SET_PHYSICS_HINGES: &str = "set_physics_hinges";
const Z_AXES: [[f32; 3]; 2] = [[0.0, 0.0, 1.0]; 2];

pub(super) fn active_hinges<'a>(
    session: &'a EditSession,
    scene: &str,
) -> Option<PhysicsHinges<'a>> {
    let project = session.project();
    project.scenes[project.scene_index(Some(scene)).ok()?].physics_hinges()
}

impl Editor {
    pub(super) fn physics_hinge_settings(&mut self, ui: &mut egui::Ui) {
        let Some(current) = active_hinges(&self.session, &self.selected) else {
            return;
        };
        let draft = self
            .hinge_draft
            .value(&self.selected, self.session.revision(), || {
                current.joints.to_vec()
            });
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut apply = None;
        egui::CollapsingHeader::new("Physics hinges")
            .default_open(true)
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    edit_hinges(ui, &current, draft);
                    if ui
                        .add_enabled(
                            draft.as_slice() != current.joints,
                            egui::Button::new("Apply hinges"),
                        )
                        .clicked()
                    {
                        apply = Some(draft.clone());
                    }
                });
            });
        if let Some(joints) = apply {
            self.execute(EditCommand::SetPhysicsHinges {
                scene: self.selected.clone(),
                joints,
            });
        }
    }
}

fn edit_hinges(ui: &mut egui::Ui, current: &PhysicsHinges<'_>, draft: &mut Vec<PhysicsHinge>) {
    let dimensions = if current.is_3d { 3 } else { 2 };
    let mut remove = None;
    for (index, joint) in draft.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.separator();
            for (endpoint, label) in ["A", "B"].into_iter().enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Body {label} index"));
                    ui.add(
                        egui::DragValue::new(&mut joint.bodies[endpoint])
                            .range(0..=current.body_count - 1),
                    );
                });
                vector(
                    ui,
                    &format!("Local anchor {label}"),
                    &mut joint.local_anchors[endpoint][..dimensions],
                );
            }
            if current.is_3d {
                let mut axes = joint.local_axes.unwrap_or(Z_AXES);
                let before = axes;
                vector(ui, "Local axis A", &mut axes[0]);
                vector(ui, "Local axis B", &mut axes[1]);
                if axes != before {
                    joint.local_axes = (axes != Z_AXES).then_some(axes);
                }
            }
            ui.checkbox(&mut joint.contacts_enabled, "Collide connected bodies");
            if ui.small_button("Remove hinge").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        draft.remove(index);
    }
    if ui
        .add_enabled(
            current.body_count >= 2 && draft.len() + current.constraints_count < MAX_PHYSICS_HINGES,
            egui::Button::new("Add hinge"),
        )
        .clicked()
    {
        draft.push(PhysicsHinge {
            bodies: [0, 1],
            local_anchors: [[0.0; 3]; 2],
            local_axes: None,
            contacts_enabled: false,
        });
    }
}

pub(super) fn vector(ui: &mut egui::Ui, label: &str, values: &mut [f32]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(values) {
            super::theme::axis_drag(
                ui,
                axis,
                egui::DragValue::new(value)
                    .speed(0.01)
                    .range(-100.0..=100.0),
            );
        }
    });
}
