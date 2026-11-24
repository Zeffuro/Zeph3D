use anyhow::Result;
use serde_json::{Value, json};

use crate::{Entity, EntityScene, EntityVisual, MAX_SCENE_ENTITIES};

use super::{
    PREFAB_VERSION, PrefabDefinition, PrefabInstance, PrefabLibrary, PrefabPlacement,
    resolve::MAX_NESTING_DEPTH, validate_prefab_library,
};

fn entity(id: &str, parent: Option<&str>) -> Entity {
    Entity {
        id: id.into(),
        name: id.into(),
        parent: parent.map(str::to_owned),
        transform: Default::default(),
        visual: Some(EntityVisual::Cube),
        components: Default::default(),
    }
}

fn definition(entities: Vec<Entity>, instances: Vec<PrefabPlacement>) -> PrefabDefinition {
    PrefabDefinition {
        version: PREFAB_VERSION,
        entities,
        instances,
    }
}

fn placement(anchor: &str, prefab: &str) -> PrefabPlacement {
    PrefabPlacement {
        anchor: anchor.into(),
        prefab: prefab.into(),
    }
}

fn scene(anchors: &[&str], prefab: &str) -> EntityScene {
    let mut scene = EntityScene::new(anchors.iter().map(|anchor| entity(anchor, None)).collect());
    scene.prefab_instances = anchors
        .iter()
        .map(|anchor| PrefabInstance::new((*anchor).into(), prefab.into()))
        .collect();
    scene
}

fn member<'a>(scene: &'a EntityScene, anchor: &str, source: &str) -> &'a Entity {
    scene
        .entities
        .iter()
        .find(|entity| {
            scene
                .prefab_member(&entity.id)
                .is_some_and(|member| member.anchor == anchor && member.source == source)
        })
        .expect("generated prefab member")
}

fn mutate_member<'a>(scene: &'a mut EntityScene, id: &str) -> &'a mut Entity {
    scene.entities.iter_mut().find(|row| row.id == id).unwrap()
}

fn simple_library() -> PrefabLibrary {
    [("kit".into(), definition(vec![entity("box", None)], vec![]))].into()
}

#[test]
fn nested_members_keep_identity_and_references_when_sources_reorder() -> Result<()> {
    let mut library = PrefabLibrary::from([
        (
            "kit".into(),
            definition(
                vec![entity("joint", Some("root")), entity("root", None)],
                vec![placement("joint", "leg"), placement("root", "leg")],
            ),
        ),
        (
            "leg".into(),
            definition(
                vec![entity("foot", Some("knee")), entity("knee", None)],
                vec![],
            ),
        ),
    ]);
    let mut scene = scene(&["left", "right"], "kit");
    scene.resolve_prefabs(&library)?;
    let joint = member(&scene, "left", "joint").id.clone();
    let knee = member(&scene, "left", "joint/knee").id.clone();
    let foot = member(&scene, "left", "joint/foot").id.clone();
    assert_eq!(
        member(&scene, "left", "joint/knee").parent,
        Some(joint.clone())
    );
    assert_eq!(
        member(&scene, "left", "joint/foot").parent,
        Some(knee.clone())
    );
    assert_ne!(foot, member(&scene, "left", "root/foot").id);
    assert_ne!(foot, member(&scene, "right", "joint/foot").id);
    scene.entities.push(entity("sensor", Some(&foot)));

    let kit = library.get_mut("kit").unwrap();
    kit.entities.reverse();
    kit.instances.reverse();
    library.get_mut("leg").unwrap().entities.reverse();
    scene.prefab_instances.reverse();
    scene.resolve_prefabs(&library)?;
    assert_eq!(member(&scene, "left", "joint").id, joint);
    assert_eq!(member(&scene, "left", "joint/knee").id, knee);
    assert_eq!(member(&scene, "left", "joint/foot").id, foot);
    let resolved = scene.clone();
    scene.resolve_prefabs(&library)?;
    assert_eq!(scene, resolved);

    let encoded = serde_json::to_string(&scene)?;
    let mut decoded: EntityScene = serde_json::from_str(&encoded)?;
    assert_eq!(decoded.entities.len(), 3);
    decoded.resolve_prefabs(&library)?;
    assert_eq!(scene, decoded);
    assert_eq!(encoded, serde_json::to_string(&decoded)?);
    Ok(())
}

#[test]
fn sparse_edits_round_trip_and_survive_prefab_source_updates() -> Result<()> {
    let mut library = simple_library();
    let mut scene = scene(&["left", "right"], "kit");
    scene.resolve_prefabs(&library)?;
    let id = member(&scene, "left", "box").id.clone();
    let before = scene.clone();
    let row = mutate_member(&mut scene, &id);
    row.name = "custom".into();
    row.visual = None;
    row.transform.translation[0] = 4.0;
    row.transform.rotation_degrees[2] = -0.0;
    row.transform.scale[1] = 2.0;
    scene.update_prefab_overrides(&before)?;
    scene.resolve_prefabs(&library)?;

    let json = serde_json::to_value(&scene)?;
    assert_eq!(json["entities"].as_array().unwrap().len(), 2);
    let patch = &json["prefab_instances"][0]["overrides"]["box"];
    assert_eq!(patch["name"], "custom");
    assert_eq!(patch["visual"], Value::Null);
    assert_eq!(patch["transform"]["translation"], json!([4.0, null, null]));
    assert_eq!(patch["transform"]["scale"], json!([null, 2.0, null]));
    let mut decoded: EntityScene = serde_json::from_value(json.clone())?;
    assert_eq!(
        decoded.prefab_instances[0].overrides["box"].visual,
        Some(None)
    );
    decoded.resolve_prefabs(&library)?;
    assert_eq!(
        member(&decoded, "left", "box").transform.rotation_degrees[2].to_bits(),
        (-0.0_f32).to_bits()
    );
    assert_eq!(json, serde_json::to_value(&decoded)?);

    let source = &mut library.get_mut("kit").unwrap().entities[0];
    source.transform.translation = [4.0, 5.0, 6.0];
    source.transform.rotation_degrees[1] = 30.0;
    source.transform.scale[1] = 3.0;
    decoded.resolve_prefabs(&library)?;
    let before = decoded.clone();
    mutate_member(&mut decoded, &id).transform.translation[2] = 9.0;
    decoded.update_prefab_overrides(&before)?;
    assert_eq!(
        decoded.prefab_instances[0].overrides["box"]
            .transform
            .translation,
        [Some(4.0), None, Some(9.0)]
    );

    let source = &mut library.get_mut("kit").unwrap().entities[0];
    source.transform.translation = [1.0, 2.0, 3.0];
    decoded.resolve_prefabs(&library)?;
    let left = member(&decoded, "left", "box");
    assert_eq!(left.name, "custom");
    assert_eq!(left.visual, None);
    assert_eq!(left.transform.translation, [4.0, 2.0, 9.0]);
    assert_eq!(left.transform.rotation_degrees[1], 30.0);
    assert_eq!(left.transform.scale, [1.0, 2.0, 1.0]);
    let right = member(&decoded, "right", "box");
    assert_eq!(right.visual, Some(EntityVisual::Cube));
    assert_eq!(right.transform.translation, [1.0, 2.0, 3.0]);

    let before = decoded.clone();
    mutate_member(&mut decoded, &id).transform.rotation_degrees[2] = 0.0;
    decoded.update_prefab_overrides(&before)?;
    assert_eq!(
        decoded.prefab_instances[0].overrides["box"]
            .transform
            .rotation_degrees,
        [None; 3]
    );
    let before = library.clone();
    library.get_mut("kit").unwrap().entities[0]
        .transform
        .rotation_degrees[0] = -0.0;
    assert_ne!(before, library);
    let before = decoded.clone();
    decoded.resolve_prefabs(&library)?;
    assert_ne!(before, decoded);
    Ok(())
}

#[test]
fn detach_keeps_order_transforms_and_authored_connections_across_reopen() -> Result<()> {
    let library = simple_library();
    let mut scene = scene(&["left", "right"], "kit");
    scene.resolve_prefabs(&library)?;
    let id = member(&scene, "right", "box").id.clone();
    scene.entities.push(entity("external", Some(&id)));
    let before = scene.clone();
    mutate_member(&mut scene, &id).transform.translation[0] = 3.0;
    scene.update_prefab_overrides(&before)?;
    let before = scene.clone();
    let expected = before.world_transforms("external")?;
    scene.detach_prefab("right")?;
    assert!(scene.prefab_member(&id).is_none());
    assert_eq!(scene.entities, before.entities);
    assert_eq!(scene.prefab_instances.len(), 1);
    let mut reopened: EntityScene = serde_json::from_str(&serde_json::to_string(&scene)?)?;
    reopened.resolve_prefabs(&library)?;
    assert_eq!(reopened, scene);
    assert_eq!(reopened.world_transforms("external")?, expected);
    Ok(())
}

#[test]
fn failed_scene_changes_keep_instance_bindings_and_resolved_geometry() -> Result<()> {
    let mut library = simple_library();
    let mut scene = scene(&["left"], "kit");
    scene.resolve_prefabs(&library)?;
    let id = member(&scene, "left", "box").id.clone();
    let before = scene.clone();
    mutate_member(&mut scene, &id).name = "custom".into();
    assert!(serde_json::to_value(&scene).is_err());
    let unsynced = scene.clone();
    assert!(
        scene
            .resolve_prefabs(&library)
            .unwrap_err()
            .to_string()
            .contains("unsynced")
    );
    assert_eq!(scene, unsynced);
    scene.update_prefab_overrides(&before)?;

    let before = scene.clone();
    mutate_member(&mut scene, &id).parent = None;
    assert!(scene.update_prefab_overrides(&before).is_err());
    assert_eq!(scene.prefab_instances, before.prefab_instances);
    scene = before.clone();
    scene.entities.retain(|row| row.id != "left");
    assert!(scene.update_prefab_overrides(&before).is_err());
    scene = before.clone();
    scene.entities.retain(|row| row.id != id);
    assert!(scene.update_prefab_overrides(&before).is_err());

    library.get_mut("kit").unwrap().entities.clear();
    scene = before.clone();
    assert!(
        scene
            .resolve_prefabs(&library)
            .unwrap_err()
            .to_string()
            .contains("orphan")
    );
    assert_eq!(scene, before);
    Ok(())
}

#[test]
fn authored_id_collision_and_missing_bindings_are_rejected() -> Result<()> {
    let library = simple_library();
    let mut scene = scene(&["left"], "kit");
    let unresolved = scene.clone();
    scene.resolve_prefabs(&library)?;
    let generated = member(&scene, "left", "box");
    let mut collision = unresolved.clone();
    collision.entities.push(entity(&generated.id, None));
    let before = collision.clone();
    assert!(
        collision
            .resolve_prefabs(&library)
            .unwrap_err()
            .to_string()
            .contains("collision")
    );
    assert_eq!(collision, before);

    let mut missing = unresolved.clone();
    missing.prefab_instances[0].anchor = "missing".into();
    assert!(
        missing
            .resolve_prefabs(&library)
            .unwrap_err()
            .to_string()
            .contains("missing prefab instance anchor")
    );
    missing.prefab_instances[0].anchor = "left".into();
    missing.prefab_instances[0].prefab = "missing".into();
    let error = missing.resolve_prefabs(&library).unwrap_err();
    assert!(format!("{error:#}").contains("unknown prefab"));
    missing = unresolved;
    missing
        .prefab_instances
        .push(missing.prefab_instances[0].clone());
    assert!(
        missing
            .resolve_prefabs(&library)
            .unwrap_err()
            .to_string()
            .contains("duplicate prefab instance anchor")
    );
    Ok(())
}

#[test]
fn unused_library_entries_are_validated_for_cycles_and_broken_schema() -> Result<()> {
    let mut library = simple_library();
    library.insert(
        "first".into(),
        definition(
            vec![entity("joint", None)],
            vec![placement("joint", "second")],
        ),
    );
    library.insert(
        "second".into(),
        definition(
            vec![entity("joint", None)],
            vec![placement("joint", "first")],
        ),
    );
    let mut scene = scene(&["left"], "kit");
    let before = scene.clone();
    let error = scene.resolve_prefabs(&library).unwrap_err();
    assert!(format!("{error:#}").contains("prefab cycle references"));
    assert_eq!(scene, before);

    let second = library.get_mut("second").unwrap();
    second.instances.clear();
    second.version = 2;
    let error = validate_prefab_library(&library).unwrap_err();
    assert!(format!("{error:#}").contains("unsupported prefab version 2"));
    let second = library.get_mut("second").unwrap();
    second.version = PREFAB_VERSION;
    second.instances.push(placement("missing", "kit"));
    let error = validate_prefab_library(&library).unwrap_err();
    assert!(format!("{error:#}").contains("missing nested prefab anchor"));
    let second = library.get_mut("second").unwrap();
    second.instances = vec![placement("joint", "kit"), placement("joint", "kit")];
    let error = validate_prefab_library(&library).unwrap_err();
    assert!(format!("{error:#}").contains("duplicate nested prefab anchor"));
    library.get_mut("second").unwrap().instances.clear();
    validate_prefab_library(&library)?;
    Ok(())
}

#[test]
fn depth_and_cardinality_are_bounded_through_previously_resolved_definitions() -> Result<()> {
    let mut library = simple_library();
    let mut nested = "kit".to_owned();
    for level in 1..MAX_NESTING_DEPTH {
        let id = format!("level-{level:02}");
        library.insert(
            id.clone(),
            definition(
                vec![entity("joint", None)],
                vec![placement("joint", &nested)],
            ),
        );
        nested = id;
    }
    validate_prefab_library(&library)?;
    library.insert(
        "too-deep".into(),
        definition(
            vec![entity("joint", None)],
            vec![placement("joint", &nested)],
        ),
    );
    let error = validate_prefab_library(&library).unwrap_err();
    assert!(format!("{error:#}").contains("prefab nesting is limited"));
    library.remove("too-deep");

    let rows = (0..127)
        .map(|i| entity(&format!("row-{i}"), None))
        .collect();
    library.insert("wide".into(), definition(rows, vec![]));
    let add_anchors = |scene: &mut EntityScene, count| {
        scene.entities.extend((0..count).map(|index| {
            let mut row = entity(&format!("anchor-{index}"), None);
            row.visual = None;
            row
        }));
    };
    let mut at_limit = scene(&["left"], "wide");
    add_anchors(&mut at_limit, MAX_SCENE_ENTITIES - 128);
    at_limit.resolve_prefabs(&library)?;
    assert_eq!(at_limit.entities.len(), MAX_SCENE_ENTITIES);
    let mut over_limit = scene(&["left", "right"], "wide");
    add_anchors(&mut over_limit, MAX_SCENE_ENTITIES + 1 - 2 * 128);
    assert!(
        over_limit
            .resolve_prefabs(&library)
            .unwrap_err()
            .to_string()
            .contains("expand the scene beyond")
    );
    library.insert(
        "overflow".into(),
        definition(
            vec![entity("joint", None), entity("spare", None)],
            vec![placement("joint", "wide")],
        ),
    );
    let error = validate_prefab_library(&library).unwrap_err();
    assert!(format!("{error:#}").contains("expands beyond the limit"));
    library.remove("overflow");
    library
        .get_mut("wide")
        .unwrap()
        .entities
        .push(entity("extra", None));
    let error = validate_prefab_library(&library).unwrap_err();
    assert!(format!("{error:#}").contains("127 entities plus its scene anchor"));
    Ok(())
}

#[test]
fn legacy_entity_scene_serialization_omits_empty_prefab_bindings() -> Result<()> {
    let authored = json!({
        "entities": [{
            "id": "root",
            "name": "root",
            "transform": {
                "translation": [0.0, 0.0, 0.0],
                "rotation_degrees": [0.0, 0.0, 0.0],
                "scale": [1.0, 1.0, 1.0]
            }
        }]
    });
    let mut scene: EntityScene = serde_json::from_value(authored.clone())?;
    scene.resolve_prefabs(&PrefabLibrary::new())?;
    assert_eq!(serde_json::to_value(&scene)?, authored);
    Ok(())
}
