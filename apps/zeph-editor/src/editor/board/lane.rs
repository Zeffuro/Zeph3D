use std::collections::HashMap;

use eframe::egui;
use zeph_render::{
    EntityScene, LaneAbilityConfig, LaneSettings, LaneTargeting, LaneUnitSettings, NavigationCell,
    NavigationSettings,
};

use super::value;

pub(super) fn settings(ui: &mut egui::Ui, scene: &EntityScene, board: &mut NavigationSettings) {
    let Some(lane) = board.lane.as_deref_mut() else {
        let response = ui.add_enabled(board.units.len() >= 4, egui::Button::new("Add lane battle"));
        if response.clicked() {
            board.lane = default_settings(scene, board).map(Box::new);
        }
        response.on_disabled_hover_text("Add at least four units to the board first.");
        return;
    };
    if ui.button("Remove lane battle").clicked() {
        board.lane = None;
        return;
    }

    let names = scene
        .entities
        .iter()
        .map(|entity| (entity.id.as_str(), entity.name.as_str()))
        .collect();
    ui.label("Assign every board unit one role and choose open cells for wave goals.");
    ui.horizontal_wrapped(|ui| {
        ui.label("Hero");
        unit_picker(ui, "hero", &board.units, &names, &mut lane.hero);
    });
    value(ui, "Hero health", &mut lane.hero_health, 1.0);
    value(ui, "Vision range (cells)", &mut lane.vision_cells, 1.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("Objective");
        unit_picker(ui, "objective", &board.units, &names, &mut lane.objective);
    });
    value(ui, "Objective health", &mut lane.objective_health, 1.0);

    ui.collapsing("Hero ability", |ui| {
        if let LaneTargeting::Burst { radius } = &mut lane.ability.targeting {
            value(ui, "Burst radius (world units)", radius, 0.1);
        }
        value(ui, "Damage", &mut lane.ability.damage, 1.0);
        value(
            ui,
            "Cooldown (ticks)",
            &mut lane.ability.cooldown_ticks,
            1.0,
        );
        value(ui, "Energy capacity", &mut lane.energy, 1.0);
        value(ui, "Energy cost", &mut lane.ability_cost, 1.0);
        value(
            ui,
            "Ticks per energy point",
            &mut lane.energy_regen_ticks,
            1.0,
        );
    });
    ui.collapsing("Wave settings", |ui| {
        value(
            ui,
            "Wave interval (ticks)",
            &mut lane.wave_interval_ticks,
            1.0,
        );
        value(ui, "Unit health", &mut lane.unit_health, 1.0);
        value(
            ui,
            "Attack range (cells)",
            &mut lane.attack_range_cells,
            1.0,
        );
        value(ui, "Attack damage", &mut lane.attack_damage, 1.0);
        value(
            ui,
            "Attack cooldown (ticks)",
            &mut lane.attack_cooldown_ticks,
            1.0,
        );
    });
    let can_add = lane.allies.len() + lane.enemies.len() + 2 < board.units.len();
    let allied = ui
        .collapsing("Allied wave units", |ui| {
            wave_units(ui, &board.units, &names, &mut lane.allies, can_add)
        })
        .body_returned
        .flatten();
    let enemy = ui
        .collapsing("Enemy wave units", |ui| {
            wave_units(ui, &board.units, &names, &mut lane.enemies, can_add)
        })
        .body_returned
        .flatten();
    lane.enemies.extend(allied);
    lane.allies.extend(enemy);
}

fn unit_picker(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    roster: &[String],
    names: &HashMap<&str, &str>,
    unit: &mut String,
) {
    let name = |id: &str| names.get(id).copied().unwrap_or("Select unit");
    egui::ComboBox::from_id_salt(salt)
        .selected_text(name(unit))
        .show_ui(ui, |ui| {
            for id in roster {
                if ui
                    .selectable_label(unit.as_str() == id.as_str(), name(id))
                    .on_hover_text(id)
                    .clicked()
                {
                    unit.clone_from(id);
                }
            }
        });
}

fn wave_units(
    ui: &mut egui::Ui,
    roster: &[String],
    names: &HashMap<&str, &str>,
    units: &mut Vec<LaneUnitSettings>,
    can_add: bool,
) -> Option<LaneUnitSettings> {
    let mut remove = None;
    let mut transfer = None;
    for (index, unit) in units.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            unit_picker(ui, index, roster, names, &mut unit.unit);
            ui.label("Goal X");
            ui.add(egui::DragValue::new(&mut unit.goal.x));
            ui.label("Z");
            ui.add(egui::DragValue::new(&mut unit.goal.z));
            if ui.small_button("Remove").clicked() {
                remove = Some(index);
            }
            if ui.small_button("Switch team").clicked() {
                transfer = Some(index);
            }
        });
    }
    if let Some(index) = transfer {
        return Some(units.remove(index));
    }
    if let Some(index) = remove {
        units.remove(index);
    }
    if ui
        .add_enabled(can_add, egui::Button::new("Add wave unit"))
        .clicked()
    {
        units.push(LaneUnitSettings {
            unit: String::new(),
            goal: NavigationCell { x: 0, z: 0 },
        });
    }
    None
}

fn default_settings(scene: &EntityScene, board: &NavigationSettings) -> Option<LaneSettings> {
    let [hero, objective, wave_units @ ..] = board.units.as_slice() else {
        return None;
    };
    let spawn_cell = |id: &str| {
        scene
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .and_then(|entity| {
                let [x, _, z] = entity.transform.translation;
                board.grid.cell([x, z])
            })
            .unwrap_or(NavigationCell { x: 0, z: 0 })
    };
    let hero_cell = spawn_cell(hero);
    let objective_cell = spawn_cell(objective);
    let mut allies = Vec::new();
    let mut enemies = Vec::new();
    for (index, unit) in wave_units.iter().enumerate() {
        let (team, goal) = if index % 2 == 0 {
            (&mut allies, objective_cell)
        } else {
            (&mut enemies, hero_cell)
        };
        team.push(LaneUnitSettings {
            unit: unit.clone(),
            goal,
        });
    }
    Some(LaneSettings {
        hero: hero.clone(),
        hero_health: 100,
        ability: LaneAbilityConfig {
            targeting: LaneTargeting::Burst {
                radius: 3.0 * board.grid.cell_size,
            },
            damage: 30,
            cooldown_ticks: 60,
        },
        energy: 100,
        ability_cost: 30,
        energy_regen_ticks: 6,
        vision_cells: 6,
        objective: objective.clone(),
        objective_health: 150,
        wave_interval_ticks: 180,
        attack_range_cells: 1,
        attack_damage: 10,
        attack_cooldown_ticks: 30,
        unit_health: 40,
        allies,
        enemies,
    })
}
