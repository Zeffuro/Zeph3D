use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use zeph_render::editing::MarkerSize;

use crate::editor::{
    Editor, scene_entities,
    workbench_inspector::{PropertyAction, PropertyRowOptions, property_row_with},
};

pub(super) struct PropertyDraft {
    scene: String,
    entity: String,
    revision: u64,
    size: f32,
}

impl Editor {
    pub(in crate::editor) fn set_extension_property(&mut self, id: &str, value: f32) -> Result<()> {
        let entry = self.extensions.find(id)?;
        ensure!(
            entry.id == MarkerSize::ID,
            "This contribution is not Marker size"
        );
        if let Some(reason) = self.marker_size_unavailable() {
            bail!("{reason}");
        }
        let entity = self.entities.selected().context("Select a marker first")?;
        self.apply_edit(MarkerSize::command(&self.selected, entity, value)?)
    }

    fn marker_size_unavailable(&self) -> Option<&'static str> {
        if self.play.active() {
            Some("Stop Play before changing Marker size.")
        } else if self.session.has_active_transaction() {
            Some("Finish or cancel the current edit before changing Marker size.")
        } else if self.entities.selection_count() != 1 {
            Some("Select one marker to change its size.")
        } else {
            None
        }
    }

    pub(in crate::editor) fn retain_marker_size_draft(&mut self) {
        let entity = self.entities.selected();
        let revision = self.session.revision();
        if self
            .extensions
            .marker_size_draft
            .as_ref()
            .is_some_and(|draft| {
                self.selected != draft.scene
                    || entity != Some(draft.entity.as_str())
                    || revision != draft.revision
            })
        {
            self.extensions.marker_size_draft = None;
        }
    }

    pub(in crate::editor) fn extension_inspector(&mut self, ui: &mut egui::Ui) {
        if self.extensions.registry.find(MarkerSize::ID).is_none()
            || !self
                .entities
                .matches_property(&[MarkerSize::LABEL, MarkerSize::ID, "extension"])
        {
            return;
        }
        let Some(entity) = scene_entities(&self.session, &self.selected)
            .and_then(|scene| self.entities.selected_entity(scene))
            .filter(|entity| MarkerSize::applies_to(&entity.id))
        else {
            return;
        };
        let original = entity.transform.scale;
        let unavailable = self.marker_size_unavailable();
        let revision = self.session.revision();
        let draft = unavailable.is_none().then(|| {
            self.extensions
                .marker_size_draft
                .get_or_insert_with(|| PropertyDraft {
                    scene: self.selected.clone(),
                    entity: entity.id.clone(),
                    revision,
                    size: original[0],
                })
        });
        let mut size = draft.as_ref().map_or(original[0], |draft| draft.size);
        let apply = ui
            .push_id(
                (MarkerSize::ID, &self.selected, &entity.id, revision),
                |ui| marker_size_row(ui, &mut size, original, unavailable),
            )
            .inner;
        if let Some(draft) = draft {
            draft.size = size;
        }
        if apply && let Err(error) = self.set_extension_property(MarkerSize::ID, size) {
            self.error = Some(format!("{error:#}"));
        }
    }
}

fn marker_size_row(
    ui: &mut egui::Ui,
    size: &mut f32,
    original: [f32; 3],
    unavailable: Option<&str>,
) -> bool {
    let unchanged = [*size; 3] == original;
    let [x, y, z] = original;
    let mixed = (x != y || x != z) && *size == x;
    let help = unavailable.unwrap_or(if mixed {
        "Scale axes have different values. Enter one multiplier to resize all three axes."
    } else {
        MarkerSize::HELP
    });
    let apply_help = unavailable.unwrap_or(if unchanged {
        "Change the size to enable Apply."
    } else if mixed {
        "Use the X scale for all three axes or enter a new multiplier."
    } else {
        "Apply the multiplier to all three scale axes."
    });
    property_row_with(
        ui,
        MarkerSize::LABEL,
        PropertyRowOptions {
            help: Some(help),
            action: Some(PropertyAction {
                label: "Apply",
                enabled: unavailable.is_none() && !unchanged,
                help: apply_help,
            }),
            ..Default::default()
        },
        |ui, label| {
            let formatter = ui.style().number_formatter.clone();
            let response = ui
                .add_enabled(
                    unavailable.is_none(),
                    egui::DragValue::new(size)
                        .speed(0.01)
                        .suffix(if mixed { "" } else { " ×" })
                        .update_while_editing(false)
                        .custom_formatter(|value, precision| {
                            if mixed && value as f32 == x {
                                "Mixed".into()
                            } else {
                                formatter.format(value, precision)
                            }
                        }),
                )
                .labelled_by(label.id)
                .on_hover_text(help)
                .on_disabled_hover_text(help);
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_label(MarkerSize::LABEL);
                node.set_description(help);
            });
        },
    )
    .1
}
