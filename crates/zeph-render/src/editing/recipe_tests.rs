use crate::{EntityScene, EntityVisual, RecipeValue};

use super::*;

const SCENE: &str = "workshop";
const RECIPE: &str = "beacon";

fn workshop() -> Result<EditSession> {
    EditSession::read_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{
                "id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"base","name":"Base"}]}
            }],
            "prefabs":{
                "beacon":{
                    "version":1,"entities":[{"id":"socket","name":"Socket"}],
                    "instances":[{"anchor":"socket","prefab":"light"}]
                },
                "light":{"version":1,"entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]}
            },
            "recipes":{"beacon":{
                "version":1,"revision":1,"title":"Beacon","prefab":"beacon",
                "parameters":{
                    "label":{"type":"text","default":"Signal","targets":[{"field":"name","member":"socket/cube"}]},
                    "lift":{"type":"number","default":1.0,"min":0.0,"max":5.0,"targets":[{"field":"translation","member":"socket/cube","axis":"y"}]},
                    "size":{"type":"number","default":2.0,"min":0.1,"max":5.0,"targets":[{"field":"uniform_scale","member":"socket/cube"}]}
                }
            }}
        }"#
        .as_slice(),
    )
}

fn request(instance: &str) -> RecipeRequest {
    RecipeRequest {
        recipe: RECIPE.into(),
        scene: SCENE.into(),
        instance: instance.into(),
        parent: Some("base".into()),
        transform: EntityTransform {
            translation: [0.2, 0.3, 0.4],
            ..Default::default()
        },
        mode: RecipeMode::Linked,
        parameters: Default::default(),
    }
}

fn scene(session: &EditSession) -> &EntityScene {
    session
        .inspect_scene(SCENE)
        .unwrap()
        .scene
        .entities()
        .unwrap()
}

fn member_id(summary: &RecipePreviewSummary) -> &str {
    &summary
        .rows
        .iter()
        .find(|row| row.source.as_deref() == Some("socket/cube"))
        .unwrap()
        .id
}

fn row<'a>(scene: &'a EntityScene, id: &str) -> &'a Entity {
    scene.entities.iter().find(|row| row.id == id).unwrap()
}

#[test]
fn recipe_preview_apply_round_trip_and_detach_share_rows_and_history() -> Result<()> {
    let mut session = workshop()?;
    let baseline = session.manifest_json()?;
    let left = request("left");
    let preview = session.preview_recipe(&left)?;
    let child = member_id(&preview.summary).to_owned();
    let member = row(&preview.scene, &child);
    assert_eq!(preview.summary.rows.len(), 3);
    assert_eq!(preview.summary.parameters["size"], RecipeValue::Number(2.0));
    assert_eq!(member.name, "Signal");
    assert_eq!(member.transform.translation, [0.0, 1.0, 0.0]);
    let socket = member.parent.as_ref().unwrap();
    assert_eq!(row(&preview.scene, socket).parent.as_deref(), Some("left"));
    assert_eq!(row(&preview.scene, "left").parent.as_deref(), Some("base"));
    assert_eq!(session.manifest_json()?, baseline);
    assert_eq!(session.revision(), 0);
    assert!(!session.can_undo());

    session.execute(EditCommand::ApplyRecipe {
        request: left.clone(),
    })?;
    assert_eq!(scene(&session), &preview.scene);
    let linked = session.manifest_json()?;
    let revision = session.revision();
    let error = session
        .execute(EditCommand::ApplyRecipe {
            request: left.clone(),
        })
        .unwrap_err();
    assert!(error.to_string().contains("duplicate entity ID"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, linked);
    let reloaded = EditSession::read_manifest(linked.as_slice())?;
    assert_eq!(scene(&reloaded), &preview.scene);
    assert_eq!(reloaded.manifest_json()?, linked);
    let provenance = scene(&reloaded).prefab_instances[0]
        .recipe
        .as_ref()
        .unwrap();
    assert_eq!(provenance.recipe, RECIPE);
    assert_eq!(provenance.revision, 1);
    assert_eq!(provenance.parameters, preview.summary.parameters);
    assert_eq!(
        provenance.generated["socket/cube"].name.as_deref(),
        Some("Signal")
    );

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, baseline);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, linked);

    let mut second = request("right");
    second
        .parameters
        .insert("lift".into(), RecipeValue::Number(4.0));
    let right = session.preview_recipe(&second)?;
    let right_child = member_id(&right.summary);
    assert_ne!(right_child, child);
    session.execute(EditCommand::ApplyRecipe { request: second })?;
    assert_eq!(row(scene(&session), &child).transform.translation[1], 1.0);
    assert_eq!(
        row(scene(&session), right_child).transform.translation[1],
        4.0
    );

    let world = preview.scene.world_transforms(&child)?;
    session.execute(EditCommand::DetachPrefab {
        scene: SCENE.into(),
        instance: "left".into(),
    })?;
    assert_eq!(scene(&session).world_transforms(&child)?, world);
    assert_eq!(
        row(scene(&session), &child).visual,
        Some(EntityVisual::Cube)
    );
    assert!(scene(&session).prefab_member(&child).is_none());
    assert_eq!(scene(&session).prefab_instances.len(), 1);
    let mut detached_session = workshop()?;
    let detached_request = RecipeRequest {
        mode: RecipeMode::Detached,
        ..left
    };
    let detached = detached_session.preview_recipe(&detached_request)?;
    assert_eq!(detached.summary.rows, preview.summary.rows);
    assert_eq!(detached.scene.world_transforms(&child)?, world);
    detached_session.execute(EditCommand::ApplyRecipe {
        request: detached_request,
    })?;
    assert_eq!(scene(&detached_session).entities, preview.scene.entities);
    assert!(scene(&detached_session).prefab_instances.is_empty());
    let saved = detached_session.manifest_json()?;
    assert_eq!(
        scene(&EditSession::read_manifest(saved.as_slice())?),
        &detached.scene
    );
    Ok(())
}

#[test]
fn recipe_refresh_preserves_manual_fields_across_convergence_and_removal() -> Result<()> {
    let mut session = workshop()?;
    let request = request("left");
    let id = member_id(&session.preview_recipe(&request)?.summary).to_owned();
    session.execute(EditCommand::ApplyRecipe { request })?;
    session.execute(EditCommand::SetEntityTransform {
        scene: SCENE.into(),
        entity: id.clone(),
        transform: EntityTransform {
            translation: [0.0, 3.0, 0.25],
            scale: [1.5, 2.0, 2.0],
            ..Default::default()
        },
    })?;
    session.execute(EditCommand::RenameEntity {
        scene: SCENE.into(),
        entity: id.clone(),
        name: "Manual name".into(),
    })?;
    session.execute(EditCommand::SetEntityVisual {
        scene: SCENE.into(),
        entity: id.clone(),
        visual: None,
    })?;

    let mut revision = session.project().recipes()[RECIPE].clone();
    revision.revision = 2;
    revision.parameters.remove("size");
    revision.parameters.remove("label");
    session.execute(EditCommand::DefineRecipe {
        recipe: RECIPE.into(),
        definition: revision.clone(),
    })?;
    let before = session.manifest_json()?;
    let mut request = RecipeRefreshRequest {
        scene: SCENE.into(),
        instance: "left".into(),
        parameters: None,
    };
    assert!(
        session
            .preview_recipe_refresh(&request)
            .unwrap_err()
            .to_string()
            .contains("unknown parameter")
    );
    assert_eq!(session.manifest_json()?, before);

    request.parameters = Some([("lift".into(), RecipeValue::Number(3.0))].into());
    let preview = session.preview_recipe_refresh(&request)?;
    let conflicts: Vec<_> = preview
        .summary
        .conflicts
        .iter()
        .map(|value| value.field.as_str())
        .collect();
    assert_eq!(conflicts, ["name", "scale.x"]);
    assert_eq!(member_id(&preview.summary), id);
    let member = row(&preview.scene, &id);
    assert_eq!(member.transform.translation, [0.0, 3.0, 0.25]);
    assert_eq!(member.transform.scale, [1.5, 1.0, 1.0]);
    assert_eq!(member.name, "Manual name");
    assert_eq!(member.visual, None);
    session.execute(EditCommand::RefreshRecipe {
        request: request.clone(),
    })?;
    assert_eq!(scene(&session), &preview.scene);
    let after = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, after);

    let mut reloaded = EditSession::read_manifest(after.as_slice())?;
    reloaded.execute(EditCommand::RefreshRecipe {
        request: request.clone(),
    })?;
    assert!(!reloaded.can_undo());
    assert!(!reloaded.is_dirty());
    assert_eq!(reloaded.manifest_json()?, after);
    revision.revision = 3;
    reloaded.execute(EditCommand::DefineRecipe {
        recipe: RECIPE.into(),
        definition: revision.clone(),
    })?;
    request.parameters = Some([("lift".into(), RecipeValue::Number(4.0))].into());
    let newer = reloaded.preview_recipe_refresh(&request)?;
    assert_eq!(newer.summary.conflicts[0].field, "translation.y");
    assert_eq!(row(&newer.scene, &id).transform.translation[1], 3.0);
    reloaded.execute(EditCommand::RefreshRecipe {
        request: request.clone(),
    })?;
    assert_eq!(scene(&reloaded), &newer.scene);

    revision.revision = 4;
    revision.prefab = "light".into();
    revision.parameters.clear();
    reloaded.execute(EditCommand::DefineRecipe {
        recipe: RECIPE.into(),
        definition: revision,
    })?;
    request.parameters = Some(Default::default());
    let before = reloaded.manifest_json()?;
    assert!(
        reloaded
            .execute(EditCommand::RefreshRecipe { request })
            .unwrap_err()
            .to_string()
            .contains("changed prefab")
    );
    assert_eq!(reloaded.manifest_json()?, before);
    Ok(())
}

#[test]
fn promoted_recipe_fields_follow_the_source_until_refreshed() -> Result<()> {
    use crate::{RecipeNumberTarget, RecipeParameter};

    let mut session = workshop()?;
    let mut definition = session.project().recipes()[RECIPE].clone();
    definition.revision = 2;
    definition.parameters.retain(|name, _| name == "size");
    let RecipeParameter::Number { targets, .. } = definition.parameters.get_mut("size").unwrap()
    else {
        unreachable!();
    };
    *targets = vec![RecipeNumberTarget::UniformScale {
        member: "socket".into(),
    }];
    session.execute(EditCommand::DefineRecipe {
        recipe: RECIPE.into(),
        definition,
    })?;
    session.execute(EditCommand::ApplyRecipe {
        request: request("left"),
    })?;
    let prior = session.manifest_json()?;
    session.execute(EditCommand::ApplyPrefabOverrides {
        scene: SCENE.into(),
        instance: "left".into(),
    })?;
    assert_eq!(
        session.prefabs()["beacon"].entities[0].transform.scale,
        [2.0; 3]
    );
    let instance = &scene(&session).prefab_instances[0];
    assert!(instance.overrides.is_empty());
    assert!(instance.recipe.as_ref().unwrap().generated.is_empty());
    let promoted = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, prior);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, promoted);

    let refresh = session.preview_recipe_refresh(&RecipeRefreshRequest {
        scene: SCENE.into(),
        instance: "left".into(),
        parameters: Some([("size".into(), RecipeValue::Number(3.0))].into()),
    })?;
    assert!(refresh.summary.conflicts.is_empty());
    assert_eq!(
        refresh
            .summary
            .rows
            .iter()
            .find(|row| row.source.as_deref() == Some("socket"))
            .unwrap()
            .transform
            .scale,
        [3.0; 3]
    );
    Ok(())
}

#[test]
fn rejected_recipe_commands_preserve_scene_revision_and_redo() -> Result<()> {
    let mut session = workshop()?;
    let mut request = request("left");
    let id = member_id(&session.preview_recipe(&request)?.summary).to_owned();
    session.execute(EditCommand::CreateEntity {
        scene: SCENE.into(),
        entity: Entity {
            id,
            name: "Existing entity".into(),
            parent: None,
            transform: Default::default(),
            visual: None,
            components: Default::default(),
        },
    })?;
    session.execute(EditCommand::SetProjectTitle {
        title: "Redo me".into(),
    })?;
    session.execute(EditCommand::Undo {})?;
    session.mark_saved()?;
    let before = session.manifest_json()?;
    let revision = session.revision();
    session.execute(EditCommand::DefineRecipe {
        recipe: RECIPE.into(),
        definition: session.project().recipes()[RECIPE].clone(),
    })?;
    let error = session.preview_recipe(&request).unwrap_err();
    assert!(format!("{error:#}").contains("generated prefab ID collision"));
    let error = session
        .execute(EditCommand::ApplyRecipe {
            request: request.clone(),
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("generated prefab ID collision"));

    request.instance = "other".into();
    request.parent = Some("missing".into());
    assert!(
        session
            .execute(EditCommand::ApplyRecipe {
                request: request.clone()
            })
            .unwrap_err()
            .to_string()
            .contains("missing parent")
    );
    request.parent = None;
    request.transform.scale = [0.0; 3];
    assert!(
        session
            .execute(EditCommand::ApplyRecipe {
                request: request.clone()
            })
            .is_err()
    );

    let mut definition = session.project().recipes()[RECIPE].clone();
    definition.revision = 2;
    definition.version = 2;
    let error = session
        .execute(EditCommand::DefineRecipe {
            recipe: RECIPE.into(),
            definition,
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("unsupported recipe version"));
    assert_eq!(session.manifest_json()?, before);
    assert_eq!(session.revision(), revision);
    assert!(!session.is_dirty());
    assert!(session.can_redo());

    session.begin_transaction()?;
    assert!(session.preview_recipe(&request).is_err());
    assert!(
        session
            .preview_transaction([EditCommand::ApplyRecipe { request }])
            .is_err()
    );
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, before);
    assert!(session.can_redo());

    let mut unavailable = session.project().recipes()[RECIPE].clone();
    unavailable.requires.push("plugin.example".into());
    session.execute(EditCommand::DefineRecipe {
        recipe: "unavailable".into(),
        definition: unavailable,
    })?;
    let baseline = session.manifest_json()?;
    let revision = session.revision();
    let request = RecipeRequest {
        recipe: "unavailable".into(),
        ..self::request("unavailable")
    };
    let error = session
        .execute(EditCommand::ApplyRecipe { request })
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("missing modules: plugin.example")
    );
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, baseline);
    Ok(())
}
