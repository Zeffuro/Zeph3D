use std::time::Duration;

use serde_json::json;
use zeph_render::{
    Project, SceneRenderer,
    action_replay::{Recorder, Recording},
    editing::{EditCommand, EditSession, EntityPropertyEdit},
};

use super::*;

mod countdown;
#[cfg(any(feature = "luau", feature = "wasm"))]
mod patrol_scripts;
#[cfg(feature = "luau")]
mod spawned_patrol;

const SAMPLE: &[u8] = include_bytes!("../../patrol.project.json");

#[test]
fn game_owned_component_edits_mix_versions_and_keep_the_prefab_base() -> Result<()> {
    register()?;
    let mut editor = EditSession::read_manifest(SAMPLE)?;
    let project = editor.project();
    let scene = project.scenes[0]
        .entities()
        .context("missing sample scene")?;
    let mover = |anchor| -> Result<String> {
        scene
            .entities
            .iter()
            .find(|entity| {
                scene
                    .prefab_member(&entity.id)
                    .is_some_and(|member| member.anchor == anchor)
            })
            .map(|entity| entity.id.clone())
            .context("missing prefab member")
    };
    let standard = mover("standard")?;
    let slow = mover("slow")?;
    let current_speed = zeph_render::components::descriptor(PATROL_ID)
        .and_then(|schema| schema.fields.iter().find(|field| field.id == "speed"))
        .context("missing current speed field")?;
    let legacy = scene.entities[0]
        .components
        .get(PATROL_ID)
        .context("missing legacy patrol")?;
    assert_eq!(legacy.field(current_speed), ComponentValue::Number(1.0));
    assert!(legacy.field_descriptor("range").is_none());
    let initial = editor.manifest_json()?;
    let change = |fields| EditCommand::SetEntityProperty {
        scene: "patrol".into(),
        entities: vec![standard.clone(), "legacy".into()],
        property: EntityPropertyEdit::ComponentFields {
            component: PATROL_ID.into(),
            fields,
        },
    };
    let range = [("range".to_owned(), Some(ComponentValue::Number(3.0)))].into();
    assert!(editor.execute(change(range)).is_err());
    assert_eq!(editor.manifest_json()?, initial);
    assert!(!editor.can_undo());
    editor.execute(change(
        [
            ("speed".to_owned(), Some(ComponentValue::Number(2.0))),
            ("enabled".to_owned(), Some(ComponentValue::Bool(false))),
        ]
        .into(),
    ))?;
    let edited = editor.manifest_json()?;
    let fields = json!({"speed": 2.0, "enabled": false});
    let renderer = SceneRenderer::new(editor.project(), 0)?;
    for id in [&standard, "legacy"] {
        let state = inspect(&renderer, id)?;
        assert_eq!(state["speed"], fields["speed"]);
        assert_eq!(state["enabled"], fields["enabled"]);
    }
    assert_eq!(inspect(&renderer, &slow)?["speed"], json!(0.5));
    let before: Value = serde_json::from_slice(&initial)?;
    let after: Value = serde_json::from_slice(&edited)?;
    assert_eq!(before["prefabs"], after["prefabs"]);
    assert_eq!(
        after["scenes"][0]["geometry"]["prefab_instances"][1]["overrides"]["mover"]["components"]
            [PATROL_ID]["fields"],
        fields
    );
    editor.execute(EditCommand::Undo {})?;
    assert_eq!(editor.manifest_json()?, initial);
    assert!(!editor.can_undo());
    editor.execute(EditCommand::Redo {})?;
    assert_eq!(editor.manifest_json()?, edited);
    let mut at_minimum: Value = serde_json::from_slice(&edited)?;
    at_minimum["scenes"][0]["geometry"]["prefab_instances"][1]["overrides"]["mover"]["components"]
        [PATROL_ID]["fields"]["range"] = json!(0.1);
    let minimum = EditSession::read_manifest(serde_json::to_vec(&at_minimum)?.as_slice())?;
    let renderer = SceneRenderer::new(minimum.project(), 0)?;
    assert_eq!(inspect(&renderer, &standard)?["range"], json!(0.1f32));
    Ok(())
}

#[test]
fn game_owned_component_migration_and_replay_keep_the_same_live_state() -> Result<()> {
    register()?;
    let editor = EditSession::read_manifest(SAMPLE)?;
    let original = editor.project();
    let migration = editor.preview_component_migration()?;
    let steps = migration.steps();
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (
            steps[0].from_version,
            steps[0].to_version,
            steps[0].scene_entities
        ),
        (1, 2, 1)
    );
    let bytes = migration.manifest().context("missing migration output")?;
    let migrated = Project::read_manifest(bytes)?;
    assert_eq!(
        migrated.scenes[0]
            .entities()
            .context("missing migrated scene")?
            .entities[0]
            .components
            .get(PATROL_ID)
            .context("missing migrated patrol")?
            .fields()["speed"],
        json!(1.0)
    );

    let mut live = SceneRenderer::new(original, 0)?;
    let trace = Recorder::new(original, &live, 0, 60, None)?
        .finish()
        .encode()?;
    let mut replayed = SceneRenderer::new(original, 0)?;
    Recording::parse(&trace)?.run(original, 0, &mut replayed, [960.0, 600.0])?;
    let mut migrated_live = SceneRenderer::new(&migrated, 0)?;
    for step in 1..=20 {
        live.advance_simulation(Duration::from_millis(50 * step))?;
    }
    for step in 1..=10 {
        migrated_live.advance_simulation(Duration::from_millis(100 * step))?;
    }
    let scene = original.scenes[0]
        .entities()
        .context("missing sample scene")?;
    let mut checked = 0;
    for entity in &scene.entities {
        if entity.components.get(PATROL_ID).is_some() {
            let state = inspect(&live, &entity.id)?;
            assert_ne!(state["distance"], json!(0.0));
            assert_eq!(state, inspect(&replayed, &entity.id)?);
            assert_eq!(state, inspect(&migrated_live, &entity.id)?);
            checked += 1;
        }
    }
    assert_eq!(checked, 3);
    assert_eq!(inspect(&live, "legacy")?["distance"], json!(1.0));
    Ok(())
}

fn inspect(renderer: &SceneRenderer, id: &str) -> Result<Value> {
    let components = renderer
        .runtime_components(id)
        .context("missing live entity")?;
    let patrol = components
        .into_iter()
        .find(|state| state.id == PATROL_ID)
        .context("missing live patrol")?;
    Ok(Value::Object(patrol.fields))
}

#[test]
fn game_owned_component_rejects_forced_static_indexing() -> Result<()> {
    register()?;
    let mut sample: Value = serde_json::from_slice(SAMPLE)?;
    sample["scenes"][0]["source_mesh_coordinates"] = json!(true);
    for hdr in [Value::Null, json!({})] {
        sample["scenes"][0]["hdr"] = hdr;
        let error = Project::read_manifest(serde_json::to_vec(&sample)?.as_slice()).unwrap_err();
        assert!(
            format!("{error:#}").contains("indexed entity scene"),
            "{error:#}"
        );
    }
    Ok(())
}
