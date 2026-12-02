use eframe::egui;
use serde_json::{Value, json};
use zeph_render::{
    EntityScene, NavigationBakeStatus, NavigationGridSettings, NavigationSettings,
    editing::EditCommand,
};

use super::{Editor, scene_entities};

mod bake;
mod lane;

pub(super) const SET_NAVIGATION: &str = "set_navigation";
pub(super) const BAKE_NAVIGATION: &str = "bake_navigation";

#[derive(Default)]
pub(super) struct Draft(Option<Fields>);

struct Fields {
    scene: String,
    revision: u64,
    value: NavigationSettings,
    seed: String,
}

impl Editor {
    pub(super) fn editable_board_settings(&self) -> Option<NavigationSettings> {
        let scene = scene_entities(&self.session, &self.selected)?;
        if let Some(board) = &scene.navigation {
            return Some((**board).clone());
        }
        if scene.character.is_some() || scene.duel.is_some() {
            return None;
        }
        let active = self.entities.selected();
        let first = scene
            .entities
            .iter()
            .filter(|entity| entity.parent.is_none())
            .min_by_key(|entity| active != Some(entity.id.as_str()))?;
        let [x, _, z] = first.transform.translation;
        Some(NavigationSettings {
            grid: NavigationGridSettings {
                width: 16,
                height: 12,
                cell_size: 1.0,
                origin: [x - 8.5, z - 6.5],
            },
            units: vec![first.id.clone()],
            obstacles: Vec::new(),
            speed: 4.0,
            seed: 1,
            crowd_avoidance: false,
            lane: None,
            bake: None,
        })
    }

    pub(super) fn navigation_bake_unavailable(&self) -> Option<&'static str> {
        let board = scene_entities(&self.session, &self.selected)
            .and_then(|scene| scene.navigation.as_deref());
        match board {
            None => Some("Add a navigation board first"),
            Some(board) if board.bake.is_none() => Some("Enable terrain baking first"),
            Some(_) if self.terrain().is_none() => Some("Add terrain to the active scene first"),
            Some(_) => None,
        }
    }

    pub(super) fn inspect_navigation_bake(&self) -> Value {
        let scene = scene_entities(&self.session, &self.selected);
        let board = scene.and_then(|scene| scene.navigation.as_deref());
        json!({
            "scene": self.selected,
            "status": scene.zip(board).map_or(NavigationBakeStatus::Disabled, |(scene, board)| {
                board.bake_status(scene)
            }),
            "effective_grid": board.map(NavigationSettings::effective_grid),
            "bake": board.and_then(|board| board.bake.as_ref()),
        })
    }

    pub(super) fn board_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let Some(current) = scene.navigation.as_deref() else {
            if scene.character.is_none() && scene.duel.is_none() && !scene.entities.is_empty() {
                let has_cameras = self
                    .camera_scene()
                    .is_some_and(|scene| !scene.cameras.is_empty());
                ui.collapsing("Navigation board", |ui| {
                    ui.weak("Grid-based unit movement and orders for strategy games.");
                    if ui
                        .add_enabled(
                            editable && !has_cameras,
                            egui::Button::new("Add navigation board"),
                        )
                        .clicked()
                        && let Some(value) = self.editable_board_settings()
                    {
                        self.execute(EditCommand::SetNavigation {
                            scene: self.selected.clone(),
                            navigation: Some(Box::new(value)),
                        });
                    }
                    if has_cameras {
                        ui.weak("Use a separate scene for the board to keep this scene's cameras.");
                    }
                });
            }
            return;
        };
        let revision = self.session.revision();
        let slot = &mut self.board_draft.0;
        if slot
            .as_ref()
            .is_none_or(|fields| fields.scene != self.selected || fields.revision != revision)
        {
            *slot = Some(Fields {
                scene: self.selected.clone(),
                revision,
                value: current.clone(),
                seed: current.seed.to_string(),
            });
        }
        let fields = slot.as_mut().expect("board settings draft");
        let mut apply = None;
        let mut rebuild = false;
        ui.collapsing("Navigation board", |ui| {
            let status = current.bake_status(scene);
            ui.add_enabled_ui(editable, |ui| {
                let draft = &mut fields.value;
                if draft.lane.is_none() {
                    bake::settings(ui, &mut draft.bake);
                }
                ui.checkbox(&mut draft.crowd_avoidance, "Crowd avoidance");
                if draft.bake.is_none() {
                    value(ui, "Columns", &mut draft.grid.width, 1.0);
                    value(ui, "Rows", &mut draft.grid.height, 1.0);
                    value(ui, "Cell size", &mut draft.grid.cell_size, 0.1);
                    value(ui, "Origin X", &mut draft.grid.origin[0], 0.1);
                    value(ui, "Origin Z", &mut draft.grid.origin[1], 0.1);
                }
                value(ui, "Movement speed", &mut draft.speed, 0.1);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Formation seed");
                    ui.add(egui::TextEdit::singleline(&mut fields.seed).desired_width(140.0));
                });
                let valid_seed = fields.seed.parse::<u64>();
                if let Ok(seed) = valid_seed {
                    draft.seed = seed;
                } else {
                    ui.label("Enter an unsigned integer seed.");
                }
                ui.collapsing("Units", |ui| roles(ui, "Add unit", scene, &mut draft.units));
                ui.collapsing("Obstacles", |ui| {
                    roles(ui, "Add obstacle", scene, &mut draft.obstacles)
                });
                if scene.terrain.is_none() && draft.bake.is_none() {
                    ui.collapsing("Lane battle", |ui| lane::settings(ui, scene, draft));
                }
                ui.horizontal_wrapped(|ui| {
                    let changed = draft != current || fields.seed != current.seed.to_string();
                    if ui
                        .add_enabled(
                            valid_seed.is_ok() && changed,
                            egui::Button::new("Apply board settings"),
                        )
                        .clicked()
                    {
                        apply = Some(draft.clone());
                    }
                    if ui
                        .add_enabled(changed, egui::Button::new("Revert changes"))
                        .clicked()
                    {
                        draft.clone_from(current);
                        fields.seed = current.seed.to_string();
                    }
                    if current.bake.is_some() {
                        rebuild = bake::rebuild_button(ui, &status, changed);
                    }
                });
            });
            if current.bake.is_some() {
                bake::preview(ui, current, &status);
            }
        });
        if let Some(value) = apply {
            self.execute(EditCommand::SetNavigation {
                scene: self.selected.clone(),
                navigation: Some(Box::new(value)),
            });
        } else if rebuild {
            self.execute(EditCommand::BakeNavigation {
                scene: self.selected.clone(),
            });
        }
    }
}

fn value(ui: &mut egui::Ui, label: &str, data: &mut impl egui::emath::Numeric, speed: f64) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(data).speed(speed));
    });
}

fn roles(ui: &mut egui::Ui, add: &str, scene: &EntityScene, targets: &mut Vec<String>) {
    let mut remove = None;
    for (index, id) in targets.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            let name = scene
                .entities
                .iter()
                .find(|entity| entity.id == *id)
                .map_or("Select root", |entity| entity.name.as_str());
            egui::ComboBox::from_id_salt((add, index))
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for entity in scene
                        .entities
                        .iter()
                        .filter(|entity| entity.parent.is_none())
                    {
                        ui.selectable_value(id, entity.id.clone(), &entity.name)
                            .on_hover_text(&entity.id);
                    }
                });
            if ui.small_button("Remove").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        targets.remove(index);
    }
    if ui.button(add).clicked() {
        targets.push(String::new());
    }
}
