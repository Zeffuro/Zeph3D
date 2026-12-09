use anyhow::{Context, Result};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    Entity, EntityScene, HudGameplayLabelBinding, RuntimeUiMode, Scene,
    components::{BOX_COLLIDER_2D_ID, ComponentValue},
    editing::{EditCommand, RuntimeUiEdit},
};
use zeph_ui::{Anchor, Intent, Layer, Layout, Node, Widget, WidgetId};

use super::{
    Editor,
    assets::STARTER_FONT,
    entities::Preset,
    ui_authoring::{document_for_scene, next_widget_id},
    workbench_inspector::property_row,
};

pub(super) const ADD_GOAL: &str = "add_goal";
pub(super) const ADD_GOAL_TRIGGER: &str = "add_goal_trigger";
const NEEDS_2D_ACTOR: &str = "Set up Top-Down Movement with positive speed, an enabled Character Body 2D and a solid 2D collider";

#[cfg(test)]
mod tests;

pub(super) struct Setup {
    scene: String,
    marker: Option<String>,
    position: [f32; 3],
    label: Option<WidgetId>,
    restart: bool,
    error: Option<String>,
}

struct UiChoices<'a> {
    document: Option<&'a AssetId>,
    new_hud: bool,
    labels: Vec<(WidgetId, String)>,
    restart_exists: bool,
    restart_widget: Option<WidgetId>,
    references: usize,
}

impl Editor {
    pub(super) fn goal_unavailable(&self) -> Option<&'static str> {
        if self.document.is_none() {
            return Some("Open a project manifest first");
        }
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return Some("Open an authored scene");
        };
        let Some(world) = scene.scene.entities() else {
            return Some("Open a scene with editable entities");
        };
        if let Some(character) = &world.character {
            return character
                .collision
                .triggers
                .as_ref()
                .is_some_and(Vec::is_empty)
                .then_some("Enable a trigger layer in Scene Settings");
        }
        if scene.scene.supports_physics_2d() {
            return goal_actor_2d(world).is_none().then_some(NEEDS_2D_ACTOR);
        }
        Some("Add a player rig first")
    }

    pub(super) fn open_goal_setup(&mut self, marker: Option<String>) -> Result<()> {
        self.ensure_scene_navigation()?;
        if let Some(reason) = self.goal_unavailable() {
            anyhow::bail!("{reason}");
        }
        let scene = self.session.inspect_scene(&self.selected)?.scene;
        if let Some(marker) = marker.as_deref()
            && let Some(reason) = scene.goal_trigger_unavailable(marker)
        {
            anyhow::bail!("{reason}");
        }
        let world = scene
            .entities()
            .context("Open a scene with editable entities")?;
        let mut position = if let Some(character) = &world.character {
            let actor = world
                .entities
                .iter()
                .find(|entity| entity.id == character.actor)
                .context("Player actor is missing")?;
            character.authored_feet(actor).to_array()
        } else {
            let actor = goal_actor_2d(world).context(NEEDS_2D_ACTOR)?;
            let (origin, _) = world
                .world_rigid_transform(&actor.id)?
                .context("Player actor is missing")?;
            origin.to_array()
        };
        if world.character.is_some() {
            position[1] += 0.7;
            position[2] -= 3.0;
        } else {
            position[0] += 3.0;
        }
        self.goal_setup = Some(Setup {
            scene: self.selected.clone(),
            marker,
            position,
            label: None,
            restart: false,
            error: None,
        });
        Ok(())
    }

    pub(super) fn show_goal_setup(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut setup) = self.goal_setup.take() else {
            return false;
        };
        if self.selected != setup.scene || self.play.active() {
            return false;
        }
        let Ok(selection) = self.session.inspect_scene(&setup.scene) else {
            return false;
        };
        let scene = selection.scene;
        let choices = self.goal_ui_choices(scene);
        let signal = self.session.project().next_goal_status(&setup.scene).ok();
        let unavailable = self.goal_unavailable();
        let is_2d = uses_2d_sensor(scene);
        let modal = egui::Modal::new(egui::Id::new("goal-finish-setup")).show(ctx, |ui| {
            ui.set_min_width(310.0);
            ui.heading("Goal / Finish");
            if let Some(marker) = &setup.marker {
                let entity = scene
                    .entities()
                    .and_then(|world| world.entities.iter().find(|entity| &entity.id == marker));
                let name = entity.map_or(marker.as_str(), |entity| entity.name.as_str());
                if is_2d
                    || entity.is_some_and(|entity| entity.components.box_trigger_3d().is_some())
                {
                    ui.label(format!("Use the trigger on {name}"));
                } else {
                    ui.label(format!("Add a Box Trigger 3D to {name}"));
                }
            } else {
                let shape = if is_2d {
                    "2D box sensor"
                } else {
                    "Box Trigger 3D"
                };
                ui.label(format!("Create a cube marker with a {shape}"));
                property_row(ui, "Position", |ui, label| {
                    ui.horizontal_wrapped(|ui| {
                        for (axis, coordinate) in
                            ["X", "Y", "Z"].into_iter().zip(&mut setup.position)
                        {
                            ui.add(
                                egui::DragValue::new(coordinate)
                                    .speed(0.1)
                                    .prefix(format!("{axis} ")),
                            )
                            .labelled_by(label);
                        }
                    });
                });
            }
            if !is_2d {
                ui.label("The trigger detects the scene's Character Controller.");
            }
            if let Some(signal) = &signal {
                ui.label(format!(
                    "Goal state {signal} changes when the player enters."
                ));
            }
            if choices.new_hud {
                ui.label("Create a HUD status label and a Pause page with Restart.");
            } else if let Some(document) = choices.document {
                let label_text = |id| {
                    choices
                        .labels
                        .iter()
                        .find(|(widget, _)| Some(*widget) == id)
                        .map_or("No HUD label", |(_, label)| label.as_str())
                };
                property_row(ui, "HUD status", |ui, label| {
                    egui::ComboBox::from_id_salt("goal-hud-label")
                        .selected_text(label_text(setup.label))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut setup.label, None, "No HUD label");
                            for (id, name) in &choices.labels {
                                ui.selectable_value(&mut setup.label, Some(*id), name);
                            }
                        })
                        .response
                        .labelled_by(label)
                        .on_hover_text("A label binding applies to this scene.");
                });
                if choices.restart_exists {
                    ui.label("Keep the existing Restart action on Pause.");
                } else if choices.restart_widget.is_some() {
                    ui.checkbox(&mut setup.restart, "Add Restart to Pause");
                    if setup.restart && choices.references > 1 {
                        ui.weak(format!(
                            "{document} is used by {} scenes.",
                            choices.references
                        ));
                    }
                }
            }
            if let Some(error) = &setup.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                let create = ui.add_enabled(unavailable.is_none(), egui::Button::new("Add Goal"));
                let create = if let Some(reason) = unavailable {
                    create.on_disabled_hover_text(reason)
                } else {
                    create
                };
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
                create.clicked()
            })
            .inner
        });
        if modal.inner {
            match self.apply_goal_setup(&setup) {
                Ok(()) => return true,
                Err(error) => setup.error = Some(format!("{error:#}")),
            }
        }
        if !modal.should_close() {
            self.goal_setup = Some(setup);
        }
        true
    }

    fn goal_ui_choices<'a>(&'a self, scene: &Scene) -> UiChoices<'a> {
        let attached = document_for_scene(&self.session, &scene.id);
        let mut choices = UiChoices {
            document: attached.map(|(id, _)| id),
            new_hud: attached.is_none() && !scene.has_runtime_ui_override(),
            labels: Vec::new(),
            restart_exists: false,
            restart_widget: None,
            references: 0,
        };
        let Some((id, document)) = attached else {
            return choices;
        };
        let can_bind =
            scene.runtime_ui_mode() == RuntimeUiMode::Override || !scene.has_runtime_ui_override();
        let _ = document.visit_widgets(|node, layer| {
            if can_bind
                && layer == Layer::Hud
                && node.kind == Widget::Label
                && !scene.hud_label_has_builtin_binding(node.id)
                && scene.hud_gameplay_label(node.id).is_none()
            {
                let label = if node.text.is_empty() {
                    format!("Label #{}", node.id)
                } else {
                    format!("{} (#{})", node.text, node.id)
                };
                choices.labels.push((node.id, label));
            }
            choices.restart_exists |= layer == Layer::Pause && is_restart(node);
        });
        choices.restart_widget = next_widget_id(document);
        choices.references = self
            .session
            .project()
            .scenes
            .iter()
            .filter(|reference| reference.runtime_ui_id() == Some(id))
            .count();
        choices
    }

    fn apply_goal_setup(&mut self, setup: &Setup) -> Result<()> {
        self.ensure_scene_navigation()?;
        anyhow::ensure!(self.selected == setup.scene, "Return to the goal's scene");
        if let Some(reason) = self.goal_unavailable() {
            anyhow::bail!("{reason}");
        }
        let scene = self.session.inspect_scene(&setup.scene)?.scene;
        let is_2d = uses_2d_sensor(scene);
        let mut edits = Vec::new();
        let marker = if let Some(marker) = &setup.marker {
            marker.clone()
        } else {
            let mut marker = self.entities.new_entity(None, &Preset::Cube)?;
            marker.name = "Goal".into();
            marker.transform.translation = setup.position;
            marker.transform.scale = [0.6, 0.7, 0.6];
            if is_2d {
                marker.components.set_present(BOX_COLLIDER_2D_ID, true)?;
                marker.components.set_field(
                    BOX_COLLIDER_2D_ID,
                    "sensor",
                    Some(ComponentValue::Bool(true)),
                )?;
            }
            let id = marker.id.clone();
            edits.push(EditCommand::CreateEntity {
                scene: setup.scene.clone(),
                entity: marker,
            });
            id
        };
        let choices = self.goal_ui_choices(scene);
        if choices.new_hud {
            let stem = setup.scene.get(..237).unwrap_or(&setup.scene);
            let document = AssetId::parse(format!("ui/{stem}-finish-ui"))?;
            self.session
                .project()
                .validate_runtime_ui_creation(&setup.scene, &document)?;
            let font = AssetId::parse(STARTER_FONT)?;
            let root = self
                .document
                .as_ref()
                .context("Open a project manifest first")?
                .project_root_identity();
            self.assets.ensure_starter_font(root, &font)?;
            edits.push(EditCommand::MakeFinishMarker {
                scene: setup.scene.clone(),
                entity: marker.clone(),
                document,
                font,
            });
        } else {
            let add_restart = setup.restart && !choices.restart_exists;
            edits.push(EditCommand::AddGoalTrigger {
                scene: setup.scene.clone(),
                entity: marker.clone(),
                offers_restart: choices.restart_exists || add_restart,
            });
            if let Some(widget) = setup.label {
                anyhow::ensure!(
                    choices.labels.iter().any(|(id, _)| *id == widget),
                    "Choose an unbound HUD label"
                );
                if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
                    edits.push(EditCommand::SetSceneRuntimeUiMode {
                        scene: setup.scene.clone(),
                        mode: RuntimeUiMode::Override,
                    });
                }
                edits.push(EditCommand::SetHudGameplayLabel {
                    scene: setup.scene.clone(),
                    widget,
                    binding: Some(HudGameplayLabelBinding {
                        variable: self.session.project().next_goal_status(&setup.scene)?,
                        prefix: String::new(),
                    }),
                });
            }
            if add_restart {
                let document = choices
                    .document
                    .context("Attach a UI document first")?
                    .clone();
                let node = restart_node(
                    choices
                        .restart_widget
                        .context("The UI document has no free widgets")?,
                )?;
                edits.push(EditCommand::EditRuntimeUi {
                    document,
                    operation: RuntimeUiEdit::AddWidget { node },
                });
            }
        }
        self.session.execute_batch("Add Goal", edits)?;
        self.refresh_entities(Some(&marker));
        self.invalidate_ui_authoring();
        self.restart_preview = Some(super::PreviewRestart::Reset);
        self.preview_pending = true;
        self.status = "Goal added".into();
        self.error = None;
        Ok(())
    }

    pub(super) fn goal_inspector_action(&mut self, ui: &mut egui::Ui) {
        if !self.scene_navigation_enabled()
            || self.entities.selection_count() != 1
            || self.goal_unavailable().is_some()
        {
            return;
        }
        let Some(marker) = self.entities.selected().map(str::to_owned) else {
            return;
        };
        if self
            .session
            .inspect_scene(&self.selected)
            .is_ok_and(|scene| scene.scene.goal_trigger_unavailable(&marker).is_none())
            && ui.button("Set up as goal…").clicked()
            && let Err(error) = self.open_goal_setup(Some(marker))
        {
            self.error = Some(format!("Goal: {error:#}"));
        }
    }
}

fn goal_actor_2d(world: &EntityScene) -> Option<&Entity> {
    world.entities.iter().find(|entity| {
        entity
            .behavior_motor_2d_speed()
            .is_some_and(|speed| speed > 0.0)
    })
}

fn uses_2d_sensor(scene: &Scene) -> bool {
    scene.supports_physics_2d()
        && scene
            .entities()
            .is_some_and(|world| world.character.is_none())
}

fn is_restart(node: &Node) -> bool {
    match &node.kind {
        Widget::Button {
            intent: Intent::HostAction { id },
        } => id.as_str() == "scene/restart",
        Widget::Button {
            intent: Intent::ActionList { actions },
        } => actions.iter().any(|id| id.as_str() == "scene/restart"),
        _ => false,
    }
}

fn restart_node(id: WidgetId) -> Result<Node> {
    Ok(Node {
        id,
        layer: Some(Layer::Pause),
        kind: Widget::Button {
            intent: Intent::HostAction {
                id: AssetId::parse("scene/restart")?,
            },
        },
        text: "Restart".into(),
        layout: Layout {
            anchor: [Anchor::End, Anchor::End],
            offset: [-20.0, -20.0],
            size: Some([116.0, 42.0]),
            ..Layout::default()
        },
        ..Node::default()
    })
}
