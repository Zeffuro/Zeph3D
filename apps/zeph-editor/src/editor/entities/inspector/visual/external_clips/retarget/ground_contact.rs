use eframe::egui;
use zeph_asset::{RetargetFootContact, RetargetGroundContact};

use super::joint_key;

pub(super) struct Draft {
    enabled: bool,
    pelvis: Option<usize>,
    left: Foot,
    right: Foot,
    travel: [f32; 2],
}

struct Foot {
    ankle: Option<usize>,
    phase: [f32; 2],
}

impl Draft {
    pub(super) fn new(joints: &[String]) -> Self {
        let keys: Vec<_> = joints.iter().map(|name| joint_key(name)).collect();
        let find = |names: &[&str]| {
            let mut matching = keys
                .iter()
                .enumerate()
                .filter(|(_, key)| names.contains(&key.as_str()));
            let (index, _) = matching.next()?;
            matching.next().is_none().then_some(index)
        };
        Self {
            enabled: false,
            pelvis: find(&[":hips"]),
            left: Foot {
                ankle: find(&["l:foot", "l:ankle"]),
                phase: [0.0; 2],
            },
            right: Foot {
                ankle: find(&["r:foot", "r:ankle"]),
                phase: [0.0; 2],
            },
            travel: [0.0; 2],
        }
    }

    pub(super) fn reset_clip(&mut self) {
        self.enabled = false;
        self.left.phase = [0.0; 2];
        self.right.phase = [0.0; 2];
        self.travel = [0.0; 2];
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, joints: &[String]) {
        ui.collapsing("Foot planting", |ui| {
            ui.checkbox(&mut self.enabled, "Bake foot planting");
            if !self.enabled {
                return;
            }
            joint_picker(ui, "Pelvis", joints, &mut self.pelvis);
            self.left.show(ui, "Left foot", joints);
            self.right.show(ui, "Right foot", joints);
            ui.weak("Use a looping in-place clip. Set when each foot stays planted. A range can cross the end of the loop.");
            ui.horizontal(|ui| {
                let label = ui.label("Travel over one loop").on_hover_text(
                    "Enter the character's planned displacement along the target rig's X and Z axes.",
                );
                ui.add(egui::DragValue::new(&mut self.travel[0]).speed(0.01).prefix("X ").suffix(" m"))
                    .labelled_by(label.id);
                ui.add(egui::DragValue::new(&mut self.travel[1]).speed(0.01).prefix("Z ").suffix(" m"))
                    .labelled_by(label.id);
            });
            if !self.can_apply() {
                ui.colored_label(ui.visuals().error_fg_color, "Choose three different joints and enter both stance ranges.");
            }
        });
    }

    pub(super) fn can_apply(&self) -> bool {
        if !self.enabled {
            return true;
        }
        match (self.pelvis, self.left.ankle, self.right.ankle) {
            (Some(pelvis), Some(left), Some(right))
                if pelvis != left && pelvis != right && left != right =>
            {
                self.left.has_stance()
                    && self.right.has_stance()
                    && self.travel.iter().all(|value| value.is_finite())
            }
            _ => false,
        }
    }

    pub(super) fn settings(&self, joints: &[String]) -> Option<RetargetGroundContact> {
        if !self.enabled || !self.can_apply() {
            return None;
        }
        let foot = |draft: &Foot| {
            Some(RetargetFootContact {
                ankle: joints.get(draft.ankle?)?.clone(),
                stance: draft.phase.map(|percent| percent / 100.0),
            })
        };
        Some(RetargetGroundContact {
            pelvis: joints.get(self.pelvis?)?.clone(),
            left: foot(&self.left)?,
            right: foot(&self.right)?,
            actor_travel_xz: self.travel,
        })
    }
}

impl Foot {
    fn show(&mut self, ui: &mut egui::Ui, label: &str, joints: &[String]) {
        ui.horizontal(|ui| {
            let description = joint_picker(ui, label, joints, &mut self.ankle);
            for (endpoint, phase) in ["Start", "End"].into_iter().zip(&mut self.phase) {
                let response = ui.label(endpoint);
                ui.add(
                    egui::DragValue::new(phase)
                        .range(0.0..=100.0)
                        .speed(0.25)
                        .suffix("%"),
                )
                .labelled_by(description.id)
                .labelled_by(response.id);
            }
        });
    }

    fn has_stance(&self) -> bool {
        let [start, end] = self.phase;
        (0.0..100.0).contains(&start)
            && (0.0..=100.0).contains(&end)
            && start != end
            && [start, end] != [0.0, 100.0]
    }
}

fn joint_picker(
    ui: &mut egui::Ui,
    label: &str,
    joints: &[String],
    current: &mut Option<usize>,
) -> egui::Response {
    let label_response = ui.label(label);
    egui::ComboBox::from_id_salt(("contact-joint", label))
        .width(130.0)
        .truncate()
        .selected_text(current.map_or("Choose joint", |index| &joints[index]))
        .show_ui(ui, |ui| {
            ui.selectable_value(current, None, "Choose joint");
            for (index, name) in joints.iter().enumerate() {
                ui.selectable_value(current, Some(index), name);
            }
        })
        .response
        .labelled_by(label_response.id);
    label_response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retarget_contact_draft_stays_opt_in_and_keeps_wrapped_stance() {
        let joints = ["hips", "foot.l", "foot.r"].map(str::to_owned);
        let mut draft = Draft::new(&joints);
        assert!(draft.can_apply());
        assert!(draft.settings(&joints).is_none());
        draft.enabled = true;
        assert!(!draft.can_apply());
        draft.left.phase = [12.5, 50.0];
        draft.right.phase = [80.0, 10.0];
        draft.travel = [0.0, 0.59];
        let settings = draft.settings(&joints).expect("configured gait");
        assert_eq!(settings.pelvis, "hips");
        assert_eq!(settings.left.ankle, "foot.l");
        assert_eq!(settings.left.stance, [0.125, 0.5]);
        assert_eq!(settings.right.ankle, "foot.r");
        assert_eq!(settings.right.stance, [0.8, 0.1]);
        assert_eq!(settings.actor_travel_xz, [0.0, 0.59]);
        draft.left.phase = [0.0, 100.0];
        assert!(!draft.can_apply());
        draft.left.phase = [12.5, 50.0];
        draft.right.ankle = draft.left.ankle;
        assert!(!draft.can_apply());
        draft.reset_clip();
        assert!(draft.can_apply());
        assert!(draft.settings(&joints).is_none());
    }
}
