use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::components::{LUAU_SCRIPT_ID, WASM_SCRIPT_ID};
use zeph_render::editing::EditCommand;
use zeph_render::{Entity, EntityVisual, HdrSettings, MAX_LOCAL_LIGHTS};

use crate::editor::{Editor, lighting};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum Preset {
    Empty,
    Cube,
    Floor,
    Wall,
    PointLight,
    SpotLight,
    Camera,
    ParticleEmitter,
    Scripted,
    RustScripted,
}

#[derive(Clone, Copy)]
struct Entry {
    preset: Preset,
    category: &'static str,
    name: &'static str,
    description: &'static str,
}

const ENTRIES: &[Entry] = &[
    Entry {
        preset: Preset::Empty,
        category: "Organization",
        name: "Group",
        description: "An empty entity with a transform for grouping objects or marking a position.",
    },
    Entry {
        preset: Preset::Cube,
        category: "Geometry",
        name: "Cube",
        description: "A unit cube for blocking out a scene.",
    },
    Entry {
        preset: Preset::Floor,
        category: "Geometry",
        name: "Floor",
        description: "A flat cube for blocking out a floor or platform.",
    },
    Entry {
        preset: Preset::Wall,
        category: "Geometry",
        name: "Wall",
        description: "A thin cube for blocking out a wall.",
    },
    Entry {
        preset: Preset::PointLight,
        category: "Lighting",
        name: "Point Light",
        description: "An attached light that shines in every direction.",
    },
    Entry {
        preset: Preset::SpotLight,
        category: "Lighting",
        name: "Spot Light",
        description: "An attached light that shines down in a cone.",
    },
    Entry {
        preset: Preset::Camera,
        category: "Cameras",
        name: "Camera",
        description: "An entity camera placed at the current viewport view.",
    },
    Entry {
        preset: Preset::ParticleEmitter,
        category: "Effects",
        name: "Particle Emitter",
        description: "An emitter with a default particle effect.",
    },
    Entry {
        preset: Preset::Scripted,
        category: "Scripting",
        name: "Luau Scripted Entity",
        description: "An entity with a Luau Script component ready for a script asset.",
    },
    Entry {
        preset: Preset::RustScripted,
        category: "Scripting",
        name: "Rust Scripted Entity",
        description: "An entity with a Rust Script component ready for a compiled project script.",
    },
];

impl Preset {
    pub(super) fn configure(self, entity: &mut Entity) -> Result<()> {
        let entry = ENTRIES
            .iter()
            .find(|entry| entry.preset == self)
            .expect("catalog preset");
        entity.name = format!("{} {}", entry.name, entity.id.trim_start_matches("entity-"));
        let scale = match self {
            Self::Cube => Some([1.0; 3]),
            Self::Floor => Some([8.0, 0.2, 8.0]),
            Self::Wall => Some([6.0, 3.0, 0.2]),
            _ => None,
        };
        if let Some(scale) = scale {
            entity.visual = Some(EntityVisual::Cube);
            entity.transform.scale = scale;
        }
        match self {
            Self::Scripted => entity.components.set_present(LUAU_SCRIPT_ID, true)?,
            Self::RustScripted => entity.components.set_present(WASM_SCRIPT_ID, true)?,
            _ => {}
        }
        Ok(())
    }

    fn is_light(self) -> bool {
        matches!(self, Self::PointLight | Self::SpotLight)
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    query: String,
    parent: Option<String>,
}

#[derive(Clone, Copy, Default)]
pub(in crate::editor) struct Availability {
    local_light: LightPlacement,
    pub camera: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum LightPlacement {
    #[default]
    Unsupported,
    EnableHdr,
    Available,
    Full,
}

impl Availability {
    pub(in crate::editor) fn for_editor(editor: &Editor) -> Self {
        let local_light = match editor.local_lights() {
            _ if !editor.supports_entity_hdr() => LightPlacement::Unsupported,
            Some(lights) if lights.len() >= MAX_LOCAL_LIGHTS => LightPlacement::Full,
            None if !editor.supports_scene_hdr() => LightPlacement::Unsupported,
            Some(_) => LightPlacement::Available,
            None => LightPlacement::EnableHdr,
        };
        Self {
            local_light,
            camera: editor.can_add_placed_camera(),
        }
    }

    fn disabled_reason(self, preset: Preset) -> Option<&'static str> {
        match preset {
            Preset::Camera if !self.camera => {
                Some("Requires a static 3D entity scene with an available camera slot.")
            }
            preset if preset.is_light() => match self.local_light {
                LightPlacement::Unsupported => Some("Requires an authored 3D entity scene."),
                LightPlacement::Full => {
                    Some("All local light slots are in use. Remove a light in Scene Settings.")
                }
                LightPlacement::EnableHdr | LightPlacement::Available => None,
            },
            _ => None,
        }
    }
}

impl Catalog {
    pub(super) fn context_menu(
        &mut self,
        response: &egui::Response,
        availability: Availability,
    ) -> Option<Preset> {
        let opening = response.secondary_clicked();
        egui::Popup::context_menu(response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.search(ui, opening, availability))
            .and_then(|response| response.inner)
    }

    pub(super) fn show(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        parent: Option<&str>,
        availability: Availability,
    ) -> Option<(Preset, Option<String>)> {
        let popup = egui::Popup::from_toggle_button_response(response)
            .id(response.id.with("create-entity-preset"));
        if !response.enabled()
            || ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape))
        {
            egui::Popup::close_id(ui.ctx(), popup.get_id());
            return None;
        }
        let opening = response.clicked() && !popup.is_open();
        if opening {
            self.parent = parent.map(str::to_owned);
        }
        let width = (ui.ctx().content_rect().width() - 16.0).clamp(0.0, 280.0);
        popup
            .width(width)
            .gap(4.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.search(ui, opening, availability))
            .and_then(|response| response.inner)
            .map(|preset| (preset, self.parent.take()))
    }

    pub(super) fn search(
        &mut self,
        ui: &mut egui::Ui,
        opening: bool,
        availability: Availability,
    ) -> Option<Preset> {
        if opening {
            self.query.clear();
        }
        ui.set_width((ui.ctx().content_rect().width() - 16.0).clamp(0.0, 280.0));
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .id_salt("entity-preset-search")
                .hint_text("Search entity presets")
                .desired_width(f32::INFINITY)
                .char_limit(128),
        );
        if opening {
            search.request_focus();
        }
        let query = self.query.to_ascii_lowercase();
        let matches = |entry: &&Entry| {
            query.split_whitespace().all(|word| {
                [entry.name, entry.category, entry.description]
                    .into_iter()
                    .any(|part| part.to_ascii_lowercase().contains(word))
            })
        };
        let available = |entry: &Entry| availability.disabled_reason(entry.preset).is_none();
        let mut picked =
            if search.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                ENTRIES
                    .iter()
                    .filter(matches)
                    .find(|entry| available(entry))
                    .map(|entry| entry.preset)
            } else {
                None
            };
        let height = 300.0_f32.min(0.6 * ui.ctx().content_rect().height());
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        if opening || search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            let mut category = None;
            for entry in ENTRIES.iter().filter(matches) {
                if category != Some(entry.category) {
                    if category.is_some() {
                        ui.add_space(4.0);
                    }
                    ui.weak(entry.category);
                    category = Some(entry.category);
                }
                let enables_hdr = entry.preset.is_light() && availability.local_light == LightPlacement::EnableHdr;
                let name = match (entry.preset, enables_hdr) {
                    (Preset::PointLight, true) => "Point Light (enable HDR)",
                    (Preset::SpotLight, true) => "Spot Light (enable HDR)",
                    _ => entry.name,
                };
                let button = ui
                    .add_enabled(
                        available(entry),
                        egui::Button::selectable(false, name),
                    )
                    .on_hover_text(if enables_hdr {
                        "Switch the scene to HDR lighting and place this light in one undoable edit."
                    } else {
                        entry.description
                    });
                let button = if let Some(reason) = availability.disabled_reason(entry.preset) {
                    button.on_disabled_hover_text(reason)
                } else {
                    button
                };
                if button.clicked() {
                    picked = Some(entry.preset);
                }
            }
            if category.is_none() {
                ui.weak("No matching entity presets");
            }
        });
        if picked.is_some() {
            ui.close();
        }
        picked
    }
}

impl Editor {
    pub(in crate::editor) fn create_entity_preset(
        &mut self,
        preset: Preset,
        parent: Option<String>,
    ) -> Result<()> {
        self.ensure_editing()?;
        let mut entity = self.entities.new_entity(parent, preset)?;
        let id = entity.id.clone();
        let scene = self.selected.clone();
        if preset.is_light() {
            return self.create_light_entity(preset, entity);
        }
        let extra = if preset == Preset::Camera {
            Some(self.place_camera_at_view(&mut entity)?)
        } else if preset == Preset::ParticleEmitter {
            Some(EditCommand::SetParticleEmitter {
                scene: scene.clone(),
                entity: id.clone(),
                emitter: Some(Default::default()),
            })
        } else {
            None
        };
        let create = EditCommand::CreateEntity { scene, entity };
        if let Some(extra) = extra {
            self.apply_entity_edit_batch([create, extra], Some(&id))
        } else {
            self.apply_edit(create)
        }
    }

    fn create_light_entity(&mut self, preset: Preset, entity: Entity) -> Result<()> {
        if let Some(reason) = Availability::for_editor(self).disabled_reason(preset) {
            anyhow::bail!("{reason}");
        }
        let scene = self.selected.clone();
        let id = entity.id.clone();
        let mut edits = Vec::with_capacity(3);
        let mut lights = if let Some(lights) = self.local_lights() {
            lights.to_vec()
        } else {
            ensure!(
                self.supports_scene_hdr(),
                "This scene cannot enable HDR lighting"
            );
            edits.push(EditCommand::SetEntityHdr {
                scene: scene.clone(),
                hdr: Some(Box::new(HdrSettings::default())),
            });
            Vec::new()
        };
        let name = std::iter::once(entity.name.clone())
            .chain((2..=lights.len() + 1).map(|copy| format!("{} ({copy})", entity.name)))
            .find(|name| lights.iter().all(|light| &light.name != name))
            .context("Choose a unique local light name")?;
        let mut light = lighting::default_local_light(name);
        light.attached_to = Some(id.clone());
        light.position = [0.0; 3];
        light.spot = (preset == Preset::SpotLight).then(lighting::default_spot_cone);
        lights.push(light);
        edits.push(EditCommand::CreateEntity {
            scene: scene.clone(),
            entity,
        });
        edits.push(EditCommand::SetLocalLights { scene, lights });
        self.apply_entity_edit_batch(edits, Some(&id))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use zeph_render::editing::EditSession;

    #[test]
    fn indexed_scene_allows_placeable_lights_with_undo_and_redo() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Catalog","default_scene":"main","scenes":[{
                "id":"main","title":"Main","background":[0,0,0],"hdr":{},
                "source_mesh_coordinates":true,
                "geometry":{"type":"entities","entities":[
                    {"id":"cube","name":"Cube","visual":{"type":"cube"}}
                ]}
            }]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let before = editor.session.manifest_json()?;
        assert!(Availability::for_editor(&editor).local_light == LightPlacement::Available);
        editor.create_entity_preset(Preset::SpotLight, Some("cube".into()))?;
        let lights = editor.local_lights().unwrap();
        assert_eq!(lights[0].attached_to.as_deref(), editor.entities.selected());
        assert!(lights[0].spot.is_some());
        let after = editor.session.manifest_json()?;
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, before);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(editor.session.manifest_json()?, after);
        Ok(())
    }

    #[test]
    fn first_light_enables_hdr_in_the_same_undoable_edit() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Catalog","default_scene":"main","scenes":[{
                "id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}
            }]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let before = editor.session.manifest_json()?;
        assert!(Availability::for_editor(&editor).local_light == LightPlacement::EnableHdr);
        assert!(
            editor
                .create_entity_preset(Preset::PointLight, Some("missing".into()))
                .is_err()
        );
        assert_eq!(editor.session.manifest_json()?, before);

        editor.create_entity_preset(Preset::PointLight, None)?;
        assert!(editor.hdr().is_some());
        assert_eq!(
            editor.local_lights().unwrap()[0].attached_to.as_deref(),
            editor.entities.selected()
        );
        let after = editor.session.manifest_json()?;
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, before);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(editor.session.manifest_json()?, after);
        Ok(())
    }

    #[test]
    fn entity_presets_create_real_objects_in_one_history_step() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Catalog","default_scene":"main","scenes":[{
                "id":"main","title":"Main","background":[0,0,0],
                "hdr":{"environment":"studio"},
                "geometry":{"type":"entities","entities":[]}
            }]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        editor.create_entity_preset(Preset::Floor, None)?;
        let floor = editor.entities.selected().unwrap().to_owned();
        editor.create_entity_preset(Preset::ParticleEmitter, Some(floor.clone()))?;
        let emitter = editor.entities.selected().unwrap().to_owned();
        editor.create_entity_preset(Preset::Scripted, Some(floor.clone()))?;
        let script = editor.entities.selected().unwrap().to_owned();
        let before_light = editor.session.manifest_json()?;
        editor.create_entity_preset(Preset::SpotLight, Some(floor.clone()))?;
        let spotlight = editor.entities.selected().unwrap().to_owned();
        let with_light = editor.session.manifest_json()?;
        let scene = editor.session.inspect_scene("main")?.scene;
        let entities = scene.entities().unwrap();
        assert_eq!(entities.entities[0].transform.scale, [8.0, 0.2, 8.0]);
        assert_eq!(entities.entities[1].parent.as_deref(), Some(floor.as_str()));
        assert!(entities.particle_emitters.contains_key(&emitter));
        assert_eq!(entities.entities[2].id, script);
        assert!(
            entities.entities[2]
                .components
                .get(LUAU_SCRIPT_ID)
                .is_some()
        );
        let light = &scene.local_lights().unwrap()[0];
        assert_eq!(light.attached_to.as_deref(), Some(spotlight.as_str()));
        assert_eq!(light.position, [0.0; 3]);
        assert!(light.spot.is_some());
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, before_light);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(editor.session.manifest_json()?, with_light);
        editor.refresh_entities(Some(&spotlight));
        assert!(editor.entity_guide_requested());
        editor.apply_edit(EditCommand::SetEntityEditorState {
            scene: "main".into(),
            entity: floor,
            state: zeph_render::EntityEditorState {
                hidden: true,
                locked: false,
            },
        })?;
        assert_eq!(editor.entities.selected(), Some(spotlight.as_str()));
        assert!(!editor.entity_guide_requested());
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, with_light);
        assert!(
            editor
                .create_entity_preset(Preset::PointLight, Some("missing".into()))
                .is_err()
        );
        assert_eq!(editor.session.manifest_json()?, with_light);
        assert_eq!(
            EditSession::read_manifest(with_light.as_slice())?.manifest_json()?,
            with_light
        );
        Ok(())
    }
}
