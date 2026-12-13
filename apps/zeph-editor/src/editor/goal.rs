use std::cell::OnceCell;

use anyhow::{Context, Result};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    Entity, EntityScene, HudGameplayLabelBinding, RuntimeUiMode, Scene,
    components::{BOX_COLLIDER_2D_ID, ComponentValue},
    editing::{EditCommand, RuntimeUiEdit},
};
use zeph_ui::{Layer, Node, Widget, WidgetId};

use self::restart::{Restart, is_restart, restart_node};

use super::{
    Editor,
    assets::STARTER_FONT,
    entities::Preset,
    ui_authoring::{DocumentTree, attachment, next_widget_id},
    workbench_inspector::{property_number_text, property_row},
};

pub(super) const ADD_GOAL: &str = "add_goal";
pub(super) const ADD_GOAL_TRIGGER: &str = "add_goal_trigger";
const NEEDS_2D_ACTOR: &str = "Set up Top-Down Movement with positive speed, an enabled Character Body 2D and a solid 2D collider";

mod hud;
mod restart;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Appearance {
    Posts,
    Cube,
}

pub(super) struct Setup {
    scene: String,
    document: Option<AssetId>,
    new_document: Option<AssetId>,
    marker: Option<String>,
    appearance: Appearance,
    position: [f32; 3],
    yaw_degrees: f32,
    label: Option<WidgetId>,
    caption: Option<(hud::CaptionCheck, bool)>,
    restart: bool,
    error: Option<anyhow::Error>,
}

struct UiChoices<'a> {
    document: Option<&'a AssetId>,
    labels: Vec<(WidgetId, String)>,
    hidden_labels: bool,
    restart: Restart,
    restart_widget: Option<WidgetId>,
    restart_scope: Option<String>,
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
        let (position, yaw_degrees) = if marker.is_some() {
            ([0.0; 3], 0.0)
        } else if world.character.is_some() {
            scene.character_goal_pose(self.session.project().collision_layers())?
        } else {
            let actor = goal_actor_2d(world).context(NEEDS_2D_ACTOR)?;
            let (origin, _) = world
                .world_rigid_transform(&actor.id)?
                .context("Player actor is missing")?;
            ([origin.x + 3.0, origin.y, origin.z], 0.0)
        };
        self.goal_setup = Some(Setup {
            scene: self.selected.clone(),
            document: scene.runtime_ui_id().cloned(),
            new_document: needs_goal_hud(scene)
                .then(|| self.session.project().next_finish_document(&self.selected))
                .transpose()?,
            appearance: if marker.is_none() && world.character.is_some() {
                Appearance::Posts
            } else {
                Appearance::Cube
            },
            marker,
            position,
            yaw_degrees,
            label: None,
            caption: None,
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
                if is_2d {
                    ui.label("Create a cube marker with a 2D box sensor");
                } else {
                    property_row(ui, "Appearance", |ui, _| {
                        ui.horizontal_wrapped(|ui| {
                            ui.radio_value(&mut setup.appearance, Appearance::Posts, "Two posts");
                            ui.radio_value(&mut setup.appearance, Appearance::Cube, "Cube");
                        });
                    });
                    ui.label(match setup.appearance {
                        Appearance::Posts => {
                            "Create a Box Trigger 3D. Expand Goal to edit Left post and Right post."
                        }
                        Appearance::Cube => "Create a cube marker with a Box Trigger 3D.",
                    });
                }
                property_row(ui, "Position", |ui, _| {
                    ui.horizontal_wrapped(|ui| {
                        let formatter = ui.style().number_formatter.clone();
                        for (axis, coordinate) in
                            ["X", "Y", "Z"].into_iter().zip(&mut setup.position)
                        {
                            let field = ui.add(
                                egui::DragValue::new(coordinate)
                                    .speed(0.1)
                                    .custom_formatter(|value, precision| {
                                        property_number_text(&formatter, value, precision, None)
                                    })
                                    .prefix(format!("{axis} ")),
                            );
                            ui.ctx().accesskit_node_builder(field.id, |node| {
                                node.set_label(format!("Position {axis}"));
                            });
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
            if let Some(document) = &setup.new_document {
                ui.add(egui::Label::new(format!("New UI Document ({document})")).truncate())
                    .on_hover_text(document.as_str());
                ui.label("Create a HUD status label and a Pause page with Restart.");
            } else if let Some(document) = choices.document {
                ui.separator();
                ui.add(egui::Label::new(format!("UI Document ({document})")).truncate())
                    .on_hover_text(document.as_str());
                choices.show(ui, &mut setup, self, scene);
            }
            if let Some(error) = &setup.error {
                ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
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
                Err(error) => setup.error = Some(error),
            }
        }
        if !modal.should_close() {
            self.goal_setup = Some(setup);
        }
        true
    }

    fn goal_ui_choices<'a>(&self, scene: &'a Scene) -> UiChoices<'a> {
        let project = self.session.project();
        let attached = scene
            .runtime_ui_id()
            .and_then(|id| Some((id, project.runtime_ui(id)?)));
        let mut choices = UiChoices {
            document: attached.map(|(id, _)| id),
            labels: Vec::new(),
            hidden_labels: false,
            restart: Restart::Unavailable,
            restart_widget: None,
            restart_scope: None,
        };
        let Some((id, document)) = attached else {
            return choices;
        };
        let can_bind =
            scene.runtime_ui_mode() == RuntimeUiMode::Override || !scene.has_runtime_ui_override();
        let tree = OnceCell::new();
        let _ = document.visit_widgets(|node, layer| {
            if can_bind
                && layer == Layer::Hud
                && node.kind == Widget::Label
                && !scene.hud_label_has_builtin_binding(node.id)
                && scene.hud_gameplay_label(node.id).is_none()
            {
                let tree = tree.get_or_init(|| DocumentTree::new(document));
                if let Some(label) = goal_label(scene, tree, node) {
                    choices.labels.push((node.id, label));
                } else {
                    choices.hidden_labels = true;
                }
            }
            if choices.restart != Restart::Available && layer == Layer::Pause && is_restart(node) {
                let tree = tree.get_or_init(|| DocumentTree::new(document));
                choices.restart = choices
                    .restart
                    .max(Restart::availability(scene, tree, node));
            }
        });
        choices.restart_widget = next_widget_id(document);
        if choices.restart != Restart::Available && choices.restart_widget.is_some() {
            let uses = attachment::document_scenes(project, id).count();
            if attachment::document_is_shared(project, id, uses) {
                choices.restart_scope = Some(if uses > 1 {
                    format!("Adding Restart changes the shared Pause page for {uses} scenes.")
                } else {
                    "Adding Restart changes the Pause page in Project Default UI.".into()
                });
            }
        }
        choices
    }

    fn apply_goal_setup(&mut self, setup: &Setup) -> Result<()> {
        self.ensure_scene_navigation()?;
        anyhow::ensure!(self.selected == setup.scene, "Return to the goal's scene");
        if let Some(reason) = self.goal_unavailable() {
            anyhow::bail!("{reason}");
        }
        let scene = self.session.inspect_scene(&setup.scene)?.scene;
        anyhow::ensure!(
            scene.runtime_ui_id() == setup.document.as_ref()
                && needs_goal_hud(scene) == setup.new_document.is_some(),
            "The UI document changed. Reopen Goal / Finish to review the HUD."
        );
        let choices = self.goal_ui_choices(scene);
        if let Some(widget) = setup.label {
            anyhow::ensure!(
                choices.labels.iter().any(|(id, _)| *id == widget),
                "Choose an available HUD label"
            );
        }
        let is_2d = uses_2d_sensor(scene);
        let mut edits = Vec::new();
        let marker = if let Some(marker) = &setup.marker {
            marker.clone()
        } else {
            let mut marker = self.entities.new_entity(None, &Preset::Cube)?;
            marker.name = "Goal".into();
            marker.transform.translation = setup.position;
            marker.transform.rotation_degrees[1] = setup.yaw_degrees;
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
        if let Some(document) = &setup.new_document {
            self.session
                .project()
                .validate_runtime_ui_creation(&setup.scene, document)
                .context("Reopen Goal / Finish to review the new UI document")?;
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
                document: document.clone(),
                font,
            });
        } else {
            let add_restart = setup.restart && choices.restart != Restart::Available;
            edits.push(EditCommand::AddGoalTrigger {
                scene: setup.scene.clone(),
                entity: marker.clone(),
                offers_restart: choices.restart == Restart::Available || add_restart,
            });
            if let Some(widget) = setup.label {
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
                let mut node = restart_node(
                    choices
                        .restart_widget
                        .context("The UI document has no free widgets")?,
                )?;
                restart::place(
                    &mut node,
                    self.session.project(),
                    &document,
                    self.runtime_ui_preview().unwrap_or_default(),
                )?;
                edits.push(EditCommand::EditRuntimeUi {
                    document,
                    operation: RuntimeUiEdit::AddWidget { node },
                });
            }
        }
        if setup.marker.is_none() && !is_2d && setup.appearance == Appearance::Posts {
            self.add_goal_posts(&setup.scene, &marker, &mut edits)?;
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

    fn add_goal_posts(
        &mut self,
        scene: &str,
        marker: &str,
        edits: &mut Vec<EditCommand>,
    ) -> Result<()> {
        // Goal binding validates a root cube. Replace only its visual after binding the trigger.
        edits.push(EditCommand::SetEntityVisual {
            scene: scene.into(),
            entity: marker.into(),
            visual: None,
        });
        for (name, x) in [("Left post", -1.0), ("Right post", 1.0)] {
            let mut post = self
                .entities
                .new_entity(Some(marker.into()), &Preset::Cube)?;
            post.name = name.into();
            post.transform.translation = [x, 0.0, 0.0];
            post.transform.scale = [0.09, 1.0, 0.09];
            edits.push(EditCommand::CreateEntity {
                scene: scene.into(),
                entity: post,
            });
        }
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

fn goal_label<'a>(scene: &Scene, tree: &DocumentTree<'a>, node: &'a Node) -> Option<String> {
    let mut conditional = false;
    let mut needs_expansion = false;
    let mut toggles = std::collections::BTreeMap::new();
    for member in tree.ancestry(node) {
        let scripted = scene.script_widget_name(member.id).is_some();
        // Disabled text still renders, but a disabled section cannot be opened.
        if let Widget::Section { initially_open } = member.kind {
            needs_expansion |= !initially_open;
            conditional = true;
        }
        if !scripted && (member.hidden || (needs_expansion && member.disabled)) {
            return None;
        }
        if let Some(rule) = scene.gameplay_visibility(member.id) {
            if toggles
                .insert(rule.variable, rule.visible_when)
                .is_some_and(|earlier| earlier != rule.visible_when)
            {
                return None;
            }
            conditional = true;
        }
        conditional |= scripted || member.visible_if.is_some();
    }
    let suffix = if conditional { ", conditional" } else { "" };
    Some(if node.text.is_empty() {
        format!("Label #{}{suffix}", node.id)
    } else {
        format!("{} (#{}{suffix})", node.text, node.id)
    })
}

fn needs_goal_hud(scene: &Scene) -> bool {
    scene.runtime_ui_id().is_none() && !scene.has_runtime_ui_override()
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
