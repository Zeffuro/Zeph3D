use anyhow::{Context, Result};
use glam::Vec3;
use zeph_asset::AssetId;
use zeph_gameplay::character::CameraRig;
use zeph_ui::Document;
#[cfg(test)]
use zeph_ui::{Intent, Widget};

use super::{Change, create::attach_created_ui};
use crate::{
    CharacterTriggerPhase, CollisionLayer, Entity, EntityScene, EntityVisual, GameplayValue,
    GameplayValueAction, HudGameplayLabelBinding, MAX_TRIGGER_CONNECTIONS, MovementBasis, Project,
    Scene, SceneCamera, TriggerConnection, UiRoot,
    character::{facing_yaw, heading_direction},
    components::{BOX_TRIGGER_3D_ID, BoxTrigger3d},
    editing::{changes, entities},
};

const START: &str = "Walk to the finish marker";
const COMPLETE: &str = "Finished! Pause to restart";
const STATUS_LABEL: u32 = 2;

mod caption;
#[cfg(test)]
mod tests_2d;

fn goal_messages(offers_restart: bool) -> [&'static str; 2] {
    [
        START,
        if offers_restart {
            COMPLETE
        } else {
            "Finished!"
        },
    ]
}

impl Scene {
    pub fn character_goal_pose(&self, layers: &[CollisionLayer]) -> Result<([f32; 3], f32)> {
        let world = self
            .entities()
            .context("Open a scene with editable entities")?;
        let character = world.character.as_ref().context("Add a player rig first")?;
        let actor = world
            .entities
            .iter()
            .find(|e| e.id == character.actor)
            .context("Player actor is missing")?;
        let feet = character.authored_feet(actor);
        let forward = match character.resolved_movement_basis() {
            MovementBasis::World => Vec3::NEG_Z,
            MovementBasis::ActorHeading => heading_direction(actor.transform.local().rotation),
            MovementBasis::CameraYaw => match self.play_camera_view() {
                Some(view) => SceneCamera::ground_heading(
                    view.authored_camera_with_layers(self, layers)?.rotation(),
                ),
                None => CameraRig::new(character.camera_config(world)?, feet)?.facing(),
            },
        };
        let position = feet + forward * 3.0 + Vec3::Y * 0.7;
        let yaw = if forward == Vec3::NEG_Z {
            0.0
        } else {
            facing_yaw(forward).to_degrees()
        };
        Ok((position.to_array(), yaw))
    }

    pub fn finish_marker_unavailable(&self, entity: &str) -> Option<&'static str> {
        self.goal_trigger_unavailable(entity).or_else(|| {
            (self.has_runtime_ui() || self.has_runtime_ui_override()).then_some(
                "This scene already has runtime UI. Add a trigger and HUD binding separately.",
            )
        })
    }

    pub fn goal_trigger_unavailable(&self, entity: &str) -> Option<&'static str> {
        let Some(scene) = self.entities() else {
            return Some("Open a scene with editable entities");
        };
        let is_2d = scene.character.is_none() && self.supports_physics_2d();
        let Some(marker) = scene.entities.iter().find(|marker| marker.id == entity) else {
            return Some(if is_2d {
                "Select a Box Collider 2D or Circle Collider 2D with Sensor enabled"
            } else {
                "Select a root cube for the finish marker"
            });
        };
        if scene.editor_state(entity).locked {
            return Some("Unlock the finish marker entity first");
        }
        if is_2d {
            sensor_unavailable(scene, marker)
        } else {
            cube_unavailable(scene, marker)
        }
    }
}

fn sensor_unavailable(scene: &EntityScene, marker: &Entity) -> Option<&'static str> {
    let Some(collider) = marker.components.collider_2d() else {
        return Some("Select a Box Collider 2D or Circle Collider 2D with Sensor enabled");
    };
    if !collider.sensor {
        return Some("Enable Sensor on the 2D collider");
    }
    if marker
        .components
        .character_body_2d()
        .is_some_and(|body| body.enabled)
        || marker.components.character_motor_3d().is_some()
    {
        return Some("Choose a fixed entity for the finish marker");
    }
    if !scene
        .entities
        .iter()
        .any(|entity| crate::physics_2d::movement_speed(entity).is_some())
    {
        return Some("Set up Top-Down Movement on a different entity first");
    }
    if scene
        .sensor_connections
        .get(&marker.id)
        .is_some_and(|connections| connections.len() >= MAX_TRIGGER_CONNECTIONS)
    {
        return Some("This sensor has reached its connection limit");
    }
    None
}

fn cube_unavailable(scene: &EntityScene, marker: &Entity) -> Option<&'static str> {
    if marker.parent.is_some() || !matches!(marker.visual, Some(EntityVisual::Cube)) {
        return Some("Select a root cube for the finish marker");
    }
    let Some(character) = &scene.character else {
        return Some("Add a Character Controller to a different root entity first");
    };
    let entity = marker.id.as_str();
    if character.actor == entity || scene.has_character_collider(entity) {
        return Some("Choose a cube without a character collider");
    }
    if marker.components.has_box_collider_3d() || marker.components.character_motor_3d().is_some() {
        return Some("Choose a cube without a Box Collider 3D or Character Motor 3D");
    }
    if let Some(reason) = marker
        .components
        .box_trigger_3d_conflict(BOX_TRIGGER_3D_ID)
        .or_else(|| {
            marker
                .components
                .bone_trigger_3d_conflict(BOX_TRIGGER_3D_ID)
        })
        .or_else(|| scene.spatial_physics_movement_conflict(marker))
    {
        return Some(reason);
    }
    if character
        .checkpoints
        .iter()
        .any(|checkpoint| checkpoint.entity == entity || checkpoint.spawn == entity)
    {
        return Some("Choose a cube that is not a checkpoint or spawn");
    }
    if character
        .collision
        .triggers
        .as_ref()
        .is_some_and(Vec::is_empty)
    {
        return Some("Enable a trigger layer in Scene Settings → Character first");
    }
    if let Some(trigger) = marker.components.box_trigger_3d() {
        if !trigger.scene_character_only {
            return Some("Set the Box Trigger 3D actor scope to Scene Character Controller only");
        }
        if trigger.connections.len() >= MAX_TRIGGER_CONNECTIONS {
            return Some("This trigger has reached its connection limit");
        }
        if trigger.membership.as_ref().is_some_and(|members| {
            !members.iter().any(|member| {
                character
                    .collision
                    .triggers
                    .as_ref()
                    .is_none_or(|layers| layers.contains(member))
            })
        }) {
            return Some("Set the trigger membership to a layer the scene character detects");
        }
    } else if marker.components.get(BOX_TRIGGER_3D_ID).is_some() {
        return Some("The Box Trigger 3D version on this entity is unavailable");
    }
    None
}

#[cfg(test)]
#[test]
fn finish_marker_requires_a_cube_without_3d_physics() -> Result<()> {
    let scene = br#"{
      "version":1,"title":"Course","default_scene":"main","scenes":[{
        "id":"main","title":"Main","background":[0,0,0],"geometry":{
          "type":"entities","character":{"actor":"actor","colliders":[]},"entities":[
            {"id":"actor","name":"Actor"},
            {"id":"marker","name":"Marker","visual":{"type":"cube"}},
            {"id":"floor","name":"Floor","visual":{"type":"cube"},
              "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"sentry","name":"Sentry","visual":{"type":"cube"},
              "components":[{"type":"zeph/character-motor-3d","version":1}]}
          ]}
      }]
    }"#;
    let mut source: serde_json::Value = serde_json::from_slice(scene)?;
    for projection in ["perspective", "orthographic"] {
        source["scenes"][0]["projection"] = projection.into();
        let project = Project::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
        let scene = &project.scenes[0];
        assert_eq!(scene.finish_marker_unavailable("marker"), None);
        for solid in ["floor", "sentry"] {
            assert!(scene.finish_marker_unavailable(solid).is_some());
        }
    }
    Ok(())
}

pub(in crate::editing) fn make_finish_marker(
    project: &mut Project,
    scene: &str,
    entity: &str,
    document: AssetId,
    font: AssetId,
) -> Result<Change> {
    let index = project.runtime_ui_creation_target(scene, &document)?;
    let target = &project.scenes[index];
    if let Some(reason) = target.finish_marker_unavailable(entity) {
        anyhow::bail!("{reason}");
    }
    let variable = project.next_goal_status(scene)?;
    let draft = goal_scene(project, index, entity, variable.clone(), true)?;
    let mut root = UiRoot::authored(document, font.clone());
    root.set_gameplay_label(
        STATUS_LABEL,
        Some(HudGameplayLabelBinding {
            variable,
            prefix: String::new(),
        }),
    );
    let mut layout = Document::from_json(include_bytes!("starter/finish.json"))?;
    let status = layout
        .nodes
        .iter_mut()
        .find(|node| node.id == STATUS_LABEL)
        .context("Missing finish status label")?;
    status.text = START.into();
    let mut scene_change = entities::replace(project, index, draft)?;
    match attach_created_ui(project, index, root, layout, font) {
        Ok(ui_change) => Ok(Change::FinishMarker(
            index,
            Box::new([scene_change, ui_change]),
        )),
        Err(error) => {
            changes::reverse(project, std::slice::from_mut(&mut scene_change));
            Err(error)
        }
    }
}

impl Project {
    pub fn next_goal_status(&self, scene: &str) -> Result<String> {
        let index = self.scene_index(Some(scene))?;
        let entities = self.scenes[index]
            .entities()
            .context("Open an authored entity scene")?;
        let shared = self.game_variables();
        Ok((0..=entities.gameplay_values.len() + shared.len())
            .map(|index| {
                if index == 0 {
                    "finish_status".into()
                } else {
                    format!("finish_status_{index}")
                }
            })
            .find(|id| !entities.gameplay_values.contains_key(id) && !shared.contains_key(id))
            .expect("one name per variable and a spare"))
    }
}

pub(in crate::editing) fn add_goal_trigger(
    project: &mut Project,
    scene: &str,
    entity: &str,
    offers_restart: bool,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let variable = project.next_goal_status(scene)?;
    let draft = goal_scene(project, index, entity, variable, offers_restart)?;
    entities::replace(project, index, draft)
}

fn goal_scene(
    project: &Project,
    index: usize,
    entity: &str,
    variable: String,
    offers_restart: bool,
) -> Result<EntityScene> {
    let scene = &project.scenes[index];
    if let Some(reason) = scene.goal_trigger_unavailable(entity) {
        anyhow::bail!("{reason}");
    }
    let authored = scene.entities().expect("checked authored scene");
    let mut draft = authored.clone();
    let [start, completion] = goal_messages(offers_restart);
    draft
        .gameplay_values
        .insert(variable.clone(), GameplayValue::Text(start.into()));
    let connection = TriggerConnection {
        event: CharacterTriggerPhase::Entered,
        variable,
        action: GameplayValueAction::Set {
            value: GameplayValue::Text(completion.into()),
        },
        once: true,
        character_2d_only: draft.character.is_none(),
    };
    if let Some(character) = &draft.character {
        let marker = draft
            .entities
            .iter_mut()
            .find(|marker| marker.id == entity)
            .expect("checked finish marker");
        let mut trigger = marker
            .components
            .box_trigger_3d()
            .cloned()
            .unwrap_or_else(|| BoxTrigger3d {
                membership: character
                    .collision
                    .triggers
                    .as_ref()
                    .and_then(|layers| layers.first())
                    .map(|layer| vec![layer.clone()]),
                scene_character_only: true,
                ..Default::default()
            });
        trigger.connections.push(connection);
        marker.components.set_present(BOX_TRIGGER_3D_ID, true)?;
        marker.components.set_box_trigger_3d(&trigger)?;
        draft.update_prefab_overrides(authored)?;
    } else {
        draft
            .sensor_connections
            .entry(entity.into())
            .or_default()
            .push(connection);
    }
    Ok(draft)
}

#[cfg(test)]
fn assert_status_panel(document: &Document) -> Result<()> {
    let mut ui = zeph_ui::Ui::new(document.clone())?;
    ui.layout([960.0, 540.0], 1.0, [0.0; 4])?;
    let item = |id| ui.items().iter().find(|item| item.id == id).unwrap();
    let label = item(STATUS_LABEL);
    let status = &document.nodes[label.node_index];
    assert!(matches!(status.kind, Widget::Label));
    let parent = item(status.parent.unwrap());
    let panel = &document.nodes[parent.node_index];
    assert!(matches!(panel.kind, Widget::Panel));
    assert!(panel.style.is_empty() && panel.image.is_none());
    let visible = label.rect.intersect(label.clip);
    assert!(!visible.is_empty());
    let backing = parent.rect.intersect(parent.clip);
    assert_eq!(backing.intersect(visible), visible);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;
    use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};

    use super::*;
    use crate::{
        CharacterSettings, SceneRenderer,
        action_replay::advance_replay_tick,
        editing::{EditCommand, EditSession},
    };

    #[test]
    fn goal_trigger_survives_replacing_the_scene_character_without_accepting_other_motors()
    -> Result<()> {
        let source = json!({
            "version": 1, "title": "Goal", "default_scene": "main", "scenes": [{
                "id": "main", "title": "Main", "background": [0, 0, 0], "geometry": {
                    "type": "entities", "character": {"actor": "player", "colliders": []},
                    "entities": [
                        {"id": "floor", "name": "Floor", "transform": {"translation": [0, -0.5, 0], "scale": [10, 0.5, 10]},
                         "components": [{"type": "zeph/box-collider-3d", "version": 1}]},
                        {"id": "player", "name": "Player", "transform": {"translation": [0, 0.05, 0]}},
                        {"id": "replacement", "name": "Replacement", "transform": {"translation": [0, 0.05, 0]}},
                        {"id": "other-motor", "name": "Other Motor", "transform": {"translation": [0, 0.05, -3]},
                         "components": [{"type": "zeph/character-motor-3d", "version": 1}]},
                        {"id": "goal", "name": "Goal", "visual": {"type": "cube"},
                         "transform": {"translation": [0, 0.75, -3], "scale": [0.6, 0.7, 0.6]}}
                    ]
                }
            }]
        });
        let mut session = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
        session.execute(EditCommand::AddGoalTrigger {
            scene: "main".into(),
            entity: "goal".into(),
            offers_restart: false,
        })?;
        let world = session.project().scenes[0].entities().unwrap();
        let original = world.character.as_ref().unwrap().clone();
        let marker = world
            .entities
            .iter()
            .find(|entity| entity.id == "goal")
            .unwrap();
        let authored_trigger = marker
            .components
            .box_trigger_3d()
            .context("new goal has no Box Trigger 3D on its marker")?
            .clone();
        assert!(authored_trigger.scene_character_only && authored_trigger.connections[0].once);
        assert!(!world.has_character_collider("goal"));

        session.execute(EditCommand::SetCharacter {
            scene: "main".into(),
            character: None,
        })?;
        let detached = Project::read_manifest(session.manifest_json()?.as_slice())?;
        let world = detached.scenes[0].entities().unwrap();
        let marker = world
            .entities
            .iter()
            .find(|entity| entity.id == "goal")
            .unwrap();
        assert_eq!(marker.components.box_trigger_3d(), Some(&authored_trigger));
        let mut player = SceneRenderer::new(&detached, 0)?;
        for tick in 0..10 {
            advance_replay_tick(&mut player, tick)?;
        }
        assert_eq!(
            player.gameplay_values().unwrap()["finish_status"],
            GameplayValue::Text(START.into())
        );

        session.execute(EditCommand::SetCharacter {
            scene: "main".into(),
            character: Some(Box::new(CharacterSettings {
                actor: "replacement".into(),
                ..original
            })),
        })?;
        let project = Project::read_manifest(session.manifest_json()?.as_slice())?;
        let mut player = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(project.input_map())?;
        for tick in 0..10 {
            advance_replay_tick(&mut player, tick)?;
        }
        assert_eq!(
            player.gameplay_values().unwrap()["finish_status"],
            GameplayValue::Text(START.into())
        );
        router.event(Event::Button {
            device: Device {
                kind: DeviceKind::Keyboard,
                id: 1,
            },
            control: Control::Keyboard(Key::W),
            pressed: true,
            modifiers: Modifiers::default(),
        })?;
        for tick in 10..80 {
            player.apply_action_input(&router.next_tick())?;
            advance_replay_tick(&mut player, tick)?;
        }
        assert_eq!(
            player.gameplay_values().unwrap()["finish_status"],
            GameplayValue::Text("Finished!".into())
        );
        Ok(())
    }

    #[test]
    fn finish_marker_rolls_back_and_restores_scene_and_hud_together() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let manifest = temp.path().join("project.json");
        fs::write(
            &manifest,
            br#"{"version":1,"title":"First Game","default_scene":"course","scenes":[
            {"id":"course","title":"Course","background":[0,0,0],"hdr":{},"geometry":{
             "type":"entities","entities":[{"id":"player","name":"Player"},
                 {"id":"marker","name":"Marker","transform":{"translation":[0,1,-4]},"visual":{"type":"cube"}}],
             "gameplay_values":{"finish_status":3},"character":{"actor":"player","colliders":[]}}}]}"#,
        )?;
        let assets = temp.path().join("assets");
        fs::create_dir_all(assets.join("texture"))?;
        let mut session = EditSession::load_manifest(&manifest)?;
        let before = session.manifest_json()?;
        let font = AssetId::parse("texture/shaped-ui-font")?;
        let document = AssetId::parse("ui/course-finish-ui")?;
        let create = EditCommand::MakeFinishMarker {
            scene: "course".into(),
            entity: "marker".into(),
            document: document.clone(),
            font: font.clone(),
        };
        let error = session.execute(create.clone()).unwrap_err();
        assert!(
            format!("{error:#}").contains("Load runtime UI font"),
            "{error:#}"
        );
        assert!(!session.can_undo());
        assert_eq!(session.manifest_json()?, before);
        assert!(session.project().runtime_ui(&document).is_none());

        fs::write(
            assets.join(font.relative_path()),
            include_bytes!("../../../../../projects/showcase/assets/texture/shaped-ui-font.zasset"),
        )?;
        let effects = session.execute_for_scene(create.clone(), "course")?;
        assert!(effects.runtime_ui && effects.entities);
        assert_status_panel(session.project().runtime_ui(&document).unwrap())?;
        let after = session.manifest_json()?;
        let revision = session.revision();
        assert!(session.execute(create).is_err());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, after);

        let effects = session.execute_for_scene(EditCommand::Undo {}, "course")?;
        assert!(effects.runtime_ui && effects.entities);
        assert_eq!(session.manifest_json()?, before);
        assert!(session.project().runtime_ui(&document).is_none());
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.manifest_json()?, after);
        fs::write(&manifest, after)?;

        let project = Project::load_manifest(&manifest)?;
        let scene = &project.scenes[0];
        let geometry = scene.entities().unwrap();
        let marker = geometry
            .entities
            .iter()
            .find(|entity| entity.id == "marker")
            .unwrap();
        let trigger = marker.components.box_trigger_3d().unwrap();
        assert!(trigger.scene_character_only && trigger.connections[0].once);
        assert_eq!(
            geometry.gameplay_values["finish_status"],
            GameplayValue::Integer(3)
        );
        assert_eq!(
            geometry.gameplay_values["finish_status_1"],
            GameplayValue::Text(START.into())
        );
        assert_eq!(
            scene.hud_gameplay_label(STATUS_LABEL).unwrap().variable,
            "finish_status_1"
        );
        let ui = project.runtime_ui(&document).unwrap();
        assert_status_panel(ui)?;
        assert!(
            ui.nodes
                .iter()
                .any(|node| matches!(&node.kind, Widget::Button {
            intent: Intent::HostAction { id },
        } if id.as_str() == "scene/restart"))
        );
        Ok(())
    }
}
