use anyhow::{Context, Result};
use zeph_asset::AssetId;
use zeph_ui::{Document, Intent, Widget};

use super::{Change, create::attach_created_ui};
use crate::{
    CharacterCollider, CharacterSettings, CharacterTriggerPhase, Entity, EntityScene, EntityVisual,
    GameplayValue, GameplayValueAction, HudGameplayLabelBinding, MAX_TRIGGER_CONNECTIONS, Project,
    Scene, TriggerConnection, UiRoot,
    editing::{changes, entities},
};

const START: &str = "Walk to the finish marker";
const COMPLETE: &str = "Finished! Pause to restart";
const STATUS_LABEL: u32 = 2;

#[cfg(test)]
mod tests_2d;

impl Scene {
    pub fn finish_marker_unavailable(&self, entity: &str) -> Option<&'static str> {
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
        let unavailable = if is_2d {
            sensor_unavailable(scene, marker)
        } else {
            cube_unavailable(scene, marker)
        };
        if let Some(reason) = unavailable {
            return Some(reason);
        }
        if self.has_runtime_ui() || self.has_runtime_ui_override() {
            return Some(
                "This scene already has runtime UI. Add a trigger and HUD binding separately.",
            );
        }
        None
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
    let mut draft = target.entities().expect("checked authored scene").clone();
    let game_variables = project.game_variables();
    let variable = (0..=draft.gameplay_values.len() + game_variables.len())
        .map(|index| {
            if index == 0 {
                "finish_status".into()
            } else {
                format!("finish_status_{index}")
            }
        })
        .find(|candidate| {
            !draft.gameplay_values.contains_key(candidate)
                && !game_variables.contains_key(candidate)
        })
        .expect("one name per variable and a spare");
    draft
        .gameplay_values
        .insert(variable.clone(), GameplayValue::Text(START.into()));
    let connection = TriggerConnection {
        event: CharacterTriggerPhase::Entered,
        variable: variable.clone(),
        action: GameplayValueAction::Set {
            value: GameplayValue::Text(COMPLETE.into()),
        },
        once: true,
    };
    if let Some(character) = &mut draft.character {
        add_character_trigger(character, entity, connection);
    } else {
        draft
            .sensor_connections
            .entry(entity.into())
            .or_default()
            .push(connection);
    }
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
    let restart = layout
        .nodes
        .iter_mut()
        .find(|node| node.id == 7)
        .context("Missing Restart button")?;
    restart.kind = Widget::Button {
        intent: Intent::HostAction {
            id: AssetId::parse(format!("scene/start/{scene}"))?,
        },
    };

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

fn add_character_trigger(
    character: &mut CharacterSettings,
    entity: &str,
    connection: TriggerConnection,
) {
    let membership = character
        .collision
        .triggers
        .as_ref()
        .and_then(|layers| layers.first())
        .map(|layer| vec![layer.clone()]);
    character.colliders.push(CharacterCollider {
        entity: entity.into(),
        membership,
        motion: None,
        trigger: true,
        connections: vec![connection],
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::editing::{EditCommand, EditSession};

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
        let collider = &geometry.character.as_ref().unwrap().colliders[0];
        assert!(collider.trigger && collider.connections[0].once);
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
        assert!(
            ui.nodes
                .iter()
                .any(|node| matches!(&node.kind, Widget::Button {
            intent: Intent::HostAction { id },
        } if id.as_str() == "scene/start/course"))
        );
        Ok(())
    }
}
