use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::{EntityScene, PrefabInstance, editing::EditCommand};

use super::{Editor, scene_entities};

#[derive(Default)]
pub(super) struct Browser {
    selected: Option<String>,
    capture_id: String,
    instance_id: String,
    parent_to_selection: bool,
}

impl Editor {
    pub(super) fn select_prefab(&mut self, prefab: Option<String>) -> Result<()> {
        if let Some(id) = &prefab {
            ensure!(
                self.session.prefabs().contains_key(id),
                "Unknown prefab {id:?}"
            );
        }
        self.prefab_browser.selected = prefab;
        Ok(())
    }

    fn selected_prefab(&self) -> Option<&str> {
        self.prefab_browser
            .selected
            .as_deref()
            .filter(|id| self.session.prefabs().contains_key(*id))
    }

    fn active_instance<'a>(&self, scene: &'a EntityScene) -> Option<&'a PrefabInstance> {
        let active = self.entities.selected()?;
        let anchor = scene
            .prefab_member(active)
            .map_or(active, |member| member.anchor.as_str());
        scene
            .prefab_instances
            .iter()
            .find(|instance| instance.anchor == anchor)
    }

    pub(super) fn inspect_prefabs(&self, prefab: Option<&str>) -> Result<Value> {
        let library = self.session.prefabs();
        let definition = prefab
            .map(|id| {
                library
                    .get(id)
                    .with_context(|| format!("Unknown prefab {id:?}"))
            })
            .transpose()?;
        let scene = scene_entities(&self.session, &self.selected);
        let instances: Vec<_> = scene.into_iter().flat_map(|scene| {
            scene.prefab_instances.iter().map(|instance| {
                let members: Vec<_> = scene.entities.iter().filter_map(|entity| {
                    let member = scene.prefab_member(&entity.id)?;
                    (member.anchor == instance.anchor)
                        .then(|| json!({"entity": entity.id, "source": member.source, "resolved": entity}))
                }).collect();
                json!({"placement": instance, "members": members})
            })
        }).collect();
        Ok(json!({
            "library": library.keys().collect::<Vec<_>>(),
            "selected": self.selected_prefab(),
            "definition": definition,
            "instances": instances,
        }))
    }

    pub(super) fn prefab_arguments(&self, action: &str) -> Option<Value> {
        match action {
            "capture_prefab" => Some(json!({
                "scene": self.selected,
                "prefab": self.available_prefab_id(),
                "entities": self.entities.selected_ids().collect::<Vec<_>>(),
            })),
            "define_prefab" => {
                let library = self.session.prefabs();
                let known = self
                    .selected_prefab()
                    .or_else(|| library.keys().next().map(String::as_str));
                Some(if let Some(id) = known {
                    json!({"prefab": id, "definition": library[id]})
                } else {
                    json!({
                        "prefab":self.available_prefab_id(),
                        "definition":{"version":1,"entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]},
                    })
                })
            }
            "instantiate_prefab" => {
                let scene = scene_entities(&self.session, &self.selected)?;
                let library = self.session.prefabs();
                Some(json!({
                    "scene": self.selected,
                    "prefab": self.selected_prefab().or_else(|| library.keys().next().map(String::as_str)),
                    "instance": available_instance_id(scene),
                    "parent": null,
                    "transform": {},
                }))
            }
            "revert_prefab_overrides" | "apply_prefab_overrides" | "detach_prefab" => {
                let scene = scene_entities(&self.session, &self.selected)?;
                let instance = self
                    .active_instance(scene)
                    .or_else(|| scene.prefab_instances.first());
                Some(
                    json!({"scene": self.selected, "instance": instance.map(|row| row.anchor.as_str())}),
                )
            }
            _ => None,
        }
    }

    fn available_prefab_id(&self) -> String {
        let library = self.session.prefabs();
        (1..=library.len() + 1)
            .map(|index| format!("prefab-{index}"))
            .find(|id| !library.contains_key(id))
            .expect("one free prefab ID")
    }

    pub(super) fn prefab_browser(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            let editable = !self.play.active() && !self.session.has_active_transaction();
            let mut selected = self.selected_prefab().map(str::to_owned);
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("prefab-definition")
                    .selected_text(selected.as_deref().unwrap_or("Select prefab"))
                    .show_ui(ui, |ui| {
                        for id in self.session.prefabs().keys() {
                            ui.selectable_value(&mut selected, Some(id.clone()), id);
                        }
                    });
                self.tool_action(ui, "define_prefab", Some("Edit definition"));
            });
            self.prefab_browser.selected = selected;

            ui.add_enabled_ui(editable, |ui| self.capture_form(ui));
            let mut edit = None;
            if let Some(scene) = scene_entities(&self.session, &self.selected) {
                if self.prefab_browser.selected.is_some() {
                    edit = ui
                        .add_enabled_ui(editable, |ui| {
                            self.prefab_browser.instantiate_form(
                                ui,
                                scene,
                                &self.selected,
                                self.entities.selected(),
                            )
                        })
                        .inner;
                }
                if let Some(instance) = self.active_instance(scene) {
                    ui.separator();
                    edit = ui
                        .add_enabled_ui(editable, |ui| {
                            instance_form(
                                ui,
                                &self.selected,
                                instance,
                                scene,
                                self.entities.selected(),
                            )
                        })
                        .inner
                        .or(edit);
                }
            }
            if let Some(edit) = edit {
                self.execute(edit);
            }
            self.recipe_package_browser(ui, editable);
            self.recipe_browser(ui, editable);
        });
    }

    fn capture_form(&mut self, ui: &mut egui::Ui) {
        let suggested = self.available_prefab_id();
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.prefab_browser.capture_id)
                    .hint_text(&suggested)
                    .char_limit(64)
                    .desired_width(115.0),
            );
            if ui
                .add_enabled(
                    self.entities.selection_count() != 0,
                    egui::Button::new("Capture selection"),
                )
                .clicked()
            {
                let id = self.prefab_browser.capture_id.trim();
                let prefab = if id.is_empty() {
                    suggested
                } else {
                    id.to_owned()
                };
                let command = EditCommand::CapturePrefab {
                    scene: self.selected.clone(),
                    prefab: prefab.clone(),
                    entities: self.entities.selected_ids().map(str::to_owned).collect(),
                };
                match self.invoke_action("capture_prefab", Some(command)) {
                    Ok(()) => {
                        self.prefab_browser.capture_id.clear();
                        self.prefab_browser.selected = Some(prefab);
                    }
                    Err(error) => self.error = Some(format!("{error:#}")),
                }
            }
        });
    }
}

impl Browser {
    fn instantiate_form(
        &mut self,
        ui: &mut egui::Ui,
        scene: &EntityScene,
        scene_id: &str,
        active_entity: Option<&str>,
    ) -> Option<EditCommand> {
        let prefab = self.selected.as_ref()?;
        let suggested = available_instance_id(scene);
        let mut edit = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.instance_id)
                    .hint_text(&suggested)
                    .char_limit(64)
                    .desired_width(115.0),
            );
            if ui.button("Instantiate").clicked() {
                let id = self.instance_id.trim();
                edit = Some(EditCommand::InstantiatePrefab {
                    scene: scene_id.to_owned(),
                    prefab: prefab.clone(),
                    instance: if id.is_empty() {
                        suggested
                    } else {
                        id.to_owned()
                    },
                    parent: active_entity
                        .filter(|_| self.parent_to_selection)
                        .map(str::to_owned),
                    transform: Default::default(),
                });
            }
        });
        ui.add_enabled(
            active_entity.is_some(),
            egui::Checkbox::new(&mut self.parent_to_selection, "Parent to selection"),
        );
        edit
    }
}

fn available_instance_id(scene: &EntityScene) -> String {
    (1..=scene.entities.len() + 1)
        .map(|index| format!("instance-{index}"))
        .find(|id| scene.entities.iter().all(|entity| &entity.id != id))
        .expect("one free entity ID")
}

fn instance_form(
    ui: &mut egui::Ui,
    scene_id: &str,
    instance: &PrefabInstance,
    scene: &EntityScene,
    active_entity: Option<&str>,
) -> Option<EditCommand> {
    ui.strong(&instance.anchor);
    ui.weak(&instance.prefab);
    if !instance.overrides.is_empty() {
        ui.collapsing(format!("Overrides ({})", instance.overrides.len()), |ui| {
            for (path, value) in &instance.overrides {
                ui.label(path);
                if let Ok(value) = serde_json::to_string(value) {
                    ui.monospace(value);
                }
            }
        });
    }
    let active_override = active_entity
        .and_then(|id| scene.prefab_member(id))
        .is_some_and(|member| instance.overrides.contains_key(&member.source));
    let has_nested_override = instance.overrides.keys().any(|path| path.contains('/'));
    let mut edit = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(active_override, egui::Button::new("Revert selected"))
            .clicked()
        {
            edit = Some(EditCommand::RevertPrefabOverrides {
                scene: scene_id.to_owned(),
                instance: instance.anchor.clone(),
                entity: active_entity.map(str::to_owned),
            });
        }
        if ui
            .add_enabled(
                !instance.overrides.is_empty(),
                egui::Button::new("Revert all"),
            )
            .clicked()
        {
            edit = Some(EditCommand::RevertPrefabOverrides {
                scene: scene_id.to_owned(),
                instance: instance.anchor.clone(),
                entity: None,
            });
        }
        if ui
            .add_enabled(
                !instance.overrides.is_empty() && !has_nested_override,
                egui::Button::new("Apply to prefab"),
            )
            .on_disabled_hover_text(if has_nested_override {
                "Edit the nested member's source definition to share its changes."
            } else {
                "This instance has no overrides."
            })
            .clicked()
        {
            edit = Some(EditCommand::ApplyPrefabOverrides {
                scene: scene_id.to_owned(),
                instance: instance.anchor.clone(),
            });
        }
        if ui.button("Detach").clicked() {
            edit = Some(EditCommand::DetachPrefab {
                scene: scene_id.to_owned(),
                instance: instance.anchor.clone(),
            });
        }
    });
    edit
}
