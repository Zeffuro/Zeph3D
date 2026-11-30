use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::{EntityScene, PrefabInstance, editing::EditCommand};

use super::{Editor, dock_drag, scene_entities, scene_tabs::available_id};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Browser {
    selected: Option<String>,
    query: String,
    capture: Option<Capture>,
    instance_id: String,
    parent_to_selection: bool,
}

struct Capture {
    scene: String,
    entities: Vec<String>,
    id: String,
    focus: bool,
    error: Option<String>,
}

#[derive(Clone)]
pub(super) struct DraggedPrefab {
    pub id: String,
    pub project_root: PathBuf,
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
            let editable = self.scene_navigation_enabled();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        editable && self.entities.selection_count() != 0,
                        egui::Button::new("Save selection as prefab…"),
                    )
                    .clicked()
                    && let Err(error) = self.open_selected_prefab_capture()
                {
                    self.error = Some(format!("{error:#}"));
                }
                self.tool_action(ui, "define_prefab", Some("Edit definition (JSON)"));
            });
            self.prefab_library(ui, editable);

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

    fn prefab_library(&mut self, ui: &mut egui::Ui, editable: bool) {
        let prefabs = self.session.prefabs();
        if prefabs.is_empty() {
            ui.weak("Save a hierarchy branch to create your first prefab.");
            return;
        }
        let browser = &mut self.prefab_browser;
        ui.add(
            egui::TextEdit::singleline(&mut browser.query)
                .hint_text("Search prefabs")
                .char_limit(64),
        );
        let query = browser.query.trim().as_bytes();
        let matches: Vec<_> = prefabs
            .keys()
            .filter(|id| {
                query.is_empty()
                    || id
                        .as_bytes()
                        .windows(query.len())
                        .any(|part| part.eq_ignore_ascii_case(query))
            })
            .collect();
        if matches.is_empty() {
            ui.weak("No matching prefabs");
        }
        let root = self.document.as_ref().map(super::Document::root);
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("prefab-library")
            .max_height(150.0)
            .show_rows(ui, height, matches.len(), |ui, rows| {
                for id in &matches[rows] {
                    let selected = browser.selected.as_ref() == Some(*id);
                    let can_drag = editable && root.is_some();
                    let sense = if can_drag {
                        egui::Sense::click_and_drag()
                    } else {
                        egui::Sense::click()
                    };
                    let response = ui.add_sized(
                        [ui.available_width(), height],
                        egui::Button::selectable(selected, *id)
                            .sense(sense)
                            .truncate(),
                    );
                    if let Some(root) = root.filter(|_| can_drag) {
                        let payload = || DraggedPrefab {
                            id: (*id).clone(),
                            project_root: root.to_owned(),
                        };
                        dock_drag::register(&response, || dock_drag::Payload::Prefab(payload()));
                        if response.drag_started_by(egui::PointerButton::Primary) {
                            response.dnd_set_drag_payload(payload());
                        }
                    }
                    if response.clicked() || response.drag_started_by(egui::PointerButton::Primary)
                    {
                        browser.selected = Some((*id).clone());
                    }
                    response.on_hover_ui(|ui| {
                        ui.label(*id);
                        if can_drag {
                            ui.weak("Drag to the viewport to place a linked instance.");
                        }
                    });
                }
            });
    }

    pub(super) fn open_selected_prefab_capture(&mut self) -> Result<()> {
        let entities = self.entities.selected_ids().map(str::to_owned).collect();
        self.open_prefab_capture(entities)
    }

    pub(super) fn open_prefab_capture(&mut self, entities: Vec<String>) -> Result<()> {
        ensure!(
            self.scene_navigation_enabled(),
            "Finish the active edit before saving a prefab"
        );
        let scene = scene_entities(&self.session, &self.selected)
            .context("Open an editable 3D entity scene")?;
        let first = entities
            .first()
            .context("Select a branch to save as a prefab")?;
        let first = scene
            .entities
            .iter()
            .find(|entity| &entity.id == first)
            .context("Selected branch is missing")?;
        let name: String = first.name.chars().take(48).collect();
        let id = available_id(&name, "prefab", |id| {
            self.session.prefabs().contains_key(id)
        });
        self.navigation.abandon_capture();
        self.prefab_browser.capture = Some(Capture {
            scene: self.selected.clone(),
            entities,
            id,
            focus: true,
            error: None,
        });
        Ok(())
    }

    pub(super) fn show_prefab_capture(&mut self, ctx: &egui::Context) -> Option<bool> {
        let mut capture = self.prefab_browser.capture.take()?;
        let modal = egui::Modal::new(egui::Id::new("prefab-capture")).show(ctx, |ui| {
            ui.set_width(300.0);
            ui.heading("Save as Prefab");
            let label = ui.label("Prefab ID");
            let field = ui
                .add(
                    egui::TextEdit::singleline(&mut capture.id)
                        .desired_width(ui.available_width())
                        .char_limit(64),
                )
                .labelled_by(label.id);
            if std::mem::take(&mut capture.focus) {
                field.request_focus();
            }
            ui.weak("Place linked copies from the Prefabs dock.");
            if let Some(error) = &capture.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    ui.close();
                    return false;
                }
                let valid = !capture.id.trim().is_empty();
                ui.add_enabled(valid, egui::Button::new("Save prefab"))
                    .clicked()
                    || (valid && enter)
            })
            .inner
        });
        if modal.inner {
            let prefab = capture.id.trim().to_owned();
            let result = (|| {
                ensure!(
                    !self.session.prefabs().contains_key(&prefab),
                    "Prefab {prefab:?} already exists"
                );
                let definition = self
                    .session
                    .prefab_for_placement(&capture.scene, &capture.entities)?;
                self.apply_edit(EditCommand::DefinePrefab {
                    prefab: prefab.clone(),
                    definition,
                })
            })();
            match result {
                Ok(()) => {
                    self.prefab_browser.query.clear();
                    self.prefab_browser.selected = Some(prefab);
                    return Some(true);
                }
                Err(error) => capture.error = Some(format!("{error:#}")),
            }
        }
        if !modal.should_close() {
            self.prefab_browser.capture = Some(capture);
        }
        Some(false)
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
        ui.add(egui::Label::new(egui::RichText::new(prefab).strong()).truncate());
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
