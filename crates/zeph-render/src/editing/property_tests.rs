use super::*;

#[test]
fn invalid_entity_animation_markers_keep_the_authored_visual_and_budget() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut project = EditSession::load(&path)?;
    let scene = "skin-playback-workshop";
    let index = project.project().scene_index(Some(scene))?;
    let source = project.project().scenes[index]
        .entities()
        .unwrap()
        .entities
        .iter()
        .find(|entity| entity.id == "slow-arm")
        .unwrap()
        .visual
        .clone()
        .unwrap();
    let before = project.manifest_json()?;
    let edit = |visual| EditCommand::SetEntityProperty {
        scene: scene.into(),
        entities: vec!["slow-arm".into()],
        property: EntityPropertyEdit::Visual {
            value: Some(visual),
        },
    };
    for (time, joint, expected) in [
        (0, 4, "greater than zero"),
        (u32::MAX, 4, "within its clip"),
        (220, u16::MAX, "missing joint"),
    ] {
        let mut visual = source.clone();
        let EntityVisual::Skinned { markers, .. } = &mut visual else {
            unreachable!()
        };
        markers[0].time_ms = time;
        markers[0].burst.as_mut().unwrap().joint = joint;
        let error = project.execute(edit(visual)).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert_eq!(project.revision(), 0);
        assert_eq!(project.manifest_json()?, before);
    }

    let mut visual = source;
    let EntityVisual::Skinned { markers, .. } = &mut visual else {
        unreachable!()
    };
    markers[0].name = "edited_signal".into();
    project.execute(edit(visual.clone()))?;
    project.execute(EditCommand::Undo {})?;
    assert_eq!(project.manifest_json()?, before);
    project.execute(EditCommand::Redo {})?;
    let reloaded = Project::read_with_assets(&path, project.manifest_json()?.as_slice())?;
    assert!(
        reloaded.scenes[index]
            .entities()
            .unwrap()
            .entities
            .iter()
            .any(|entity| entity.id == "slow-arm" && entity.visual.as_ref() == Some(&visual))
    );

    let repeated: Vec<_> = (0..65)
        .map(|id| serde_json::json!({"id": format!("slot-{id}"), "name": "Rig", "visual": &visual}))
        .collect();
    let manifest = serde_json::json!({"version": 1, "title": "Marker budget", "default_scene": "marker-budget", "scenes": [
        {"id": "marker-budget", "title": "Marker budget", "background": [0,0,0], "geometry": {"type": "entities", "entities": repeated}}
    ]});
    let error = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("64 animation tracks"),
        "{error:#}"
    );
    Ok(())
}
use crate::EntityScene;
use std::path::Path;

fn showcase() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

fn workshop_property(ids: &[&str], property: EntityPropertyEdit) -> EditCommand {
    EditCommand::SetEntityProperty {
        scene: "entity-workshop".into(),
        entities: ids.iter().map(|id| (*id).into()).collect(),
        property,
    }
}

fn translation_x(value: f32) -> EntityPropertyEdit {
    EntityPropertyEdit::Transform {
        property: EntityTransformField::Translation,
        axis: EntityAxis::X,
        value,
    }
}

#[test]
fn entity_translation_batch_validates_final_navigation_placement_and_undoes_once() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let scene = "navigation-course";
    let original = session.manifest_json()?;
    let entities = session.inspect_scene(scene)?.scene.entities().unwrap();
    let position = |id| {
        entities
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .unwrap()
            .transform
            .translation
    };
    let first = position("unit-one");
    let second = position("unit-two");
    assert!(!session.apply_entity_translations(scene, &[("unit-one", first)])?);
    assert!(
        session
            .apply_entity_translations(scene, &[("unit-one", second)])
            .is_err()
    );
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());

    assert!(
        session.apply_entity_translations(scene, &[("unit-one", second), ("unit-two", first)],)?
    );
    assert_eq!(
        session.undo_history().next_back(),
        Some("Apply entity positions")
    );
    let swapped = session.manifest_json()?;
    assert_ne!(swapped, original);
    let saved = EditSession::read_manifest(swapped.as_slice())?;
    assert_eq!(saved.manifest_json()?, swapped);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, swapped);
    Ok(())
}

#[test]
fn typed_mixed_property_edits_restore_exact_authored_values_and_history() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let initial = session.manifest_json()?;
    let entities = |session: &EditSession| -> Result<EntityScene> {
        Ok(session
            .inspect_scene("entity-workshop")?
            .scene
            .entities()
            .context("missing authored scene")?
            .clone())
    };
    let mut expected = entities(&session)?;
    let ids = ["left-marker", "right-marker"];
    assert_ne!(
        expected.entities[2].transform.translation[0],
        expected.entities[3].transform.translation[0]
    );
    let command = serde_json::from_str(
        r#"{"command":"set_entity_property","scene":"entity-workshop","entities":["left-marker","right-marker"],"property":{"field":"transform","property":"translation","axis":"x","value":-0.125}}"#,
    )?;
    session.execute(command)?;
    for entity in &mut expected.entities {
        if ids.contains(&entity.id.as_str()) {
            entity.transform.translation[0] = -0.125;
        }
    }
    assert_eq!(entities(&session)?, expected);
    let edited = session.manifest_json()?;
    assert_eq!(
        EditSession::read_manifest(edited.as_slice())?.manifest_json()?,
        edited
    );
    assert!(session.is_dirty());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.is_dirty());
    assert!(!session.can_undo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, edited);
    session.mark_saved()?;

    let mesh = EntityVisual::Mesh {
        asset: AssetId::parse("mesh/beacon")?,
        material: None,
    };
    session.execute(workshop_property(
        &["assembly", "beacon"],
        EntityPropertyEdit::Visual {
            value: Some(mesh.clone()),
        },
    ))?;
    session.execute(workshop_property(
        &["assembly", "beacon"],
        EntityPropertyEdit::Visual { value: None },
    ))?;
    session.execute(EditCommand::Undo {})?;
    let after_add = entities(&session)?;
    for entity in &after_add.entities[..2] {
        assert_eq!(entity.visual.as_ref(), Some(&mesh));
    }
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, edited);
    assert!(!session.is_dirty());
    session.execute(workshop_property(&ids, translation_x(-0.125)))?;
    assert!(!session.is_dirty());
    assert!(session.can_redo());
    Ok(())
}

#[test]
fn failed_mixed_property_edits_leave_prior_preview_and_committed_state_intact() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    let original = session.manifest_json()?;
    let ids = ["assembly", "left-marker"];
    for (command, message) in [
        (
            workshop_property(&[], translation_x(1.0)),
            "select at least one entity",
        ),
        (
            workshop_property(&["assembly", "missing"], translation_x(1.0)),
            "unknown entity",
        ),
        (
            workshop_property(&["assembly", "assembly"], translation_x(1.0)),
            "duplicate entity",
        ),
        (
            workshop_property(&ids, translation_x(f32::NAN)),
            "finite values",
        ),
        (
            workshop_property(&ids, EntityPropertyEdit::Name { value: " ".into() }),
            "invalid name",
        ),
        (
            workshop_property(
                &ids,
                EntityPropertyEdit::Transform {
                    property: EntityTransformField::Scale,
                    axis: EntityAxis::Z,
                    value: 0.0,
                },
            ),
            "nonzero scale",
        ),
        (
            workshop_property(
                &ids,
                EntityPropertyEdit::Visual {
                    value: Some(EntityVisual::Mesh {
                        asset: AssetId::parse("mesh/missing")?,
                        material: None,
                    }),
                },
            ),
            "mesh/missing",
        ),
    ] {
        let error = session.execute(command).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        assert_eq!(session.manifest_json()?, original);
        assert!(!session.can_undo());
        assert!(!session.is_dirty());
    }

    session.begin_transaction()?;
    session.preview_transaction([workshop_property(&ids, translation_x(2.0))])?;
    let preview = session.manifest_json()?;
    let error = session
        .preview_transaction([workshop_property(&ids, translation_x(900_000.0))])
        .unwrap_err();
    assert!(error.to_string().contains("left-marker"), "{error:#}");
    assert_eq!(session.manifest_json()?, preview);
    assert_eq!(session.revision(), 0);
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());

    session.begin_transaction()?;
    session.preview_transaction([workshop_property(&ids, translation_x(2.0))])?;
    assert!(session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, preview);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn cold_skinned_visual_edits_validate_before_changing_history_or_caches() -> Result<()> {
    let path = showcase();
    let manifest = serde_json::json!({
        "version": 1,
        "title": "Skinned visual edits",
        "default_scene": "entity-workshop",
        "scenes": [{
            "id": "entity-workshop",
            "title": "Workshop",
            "background": [0.0, 0.0, 0.0],
            "geometry": {"type": "entities", "entities": [
                {"id": "rig", "name": "Rig", "visual": {"type": "cube"}}
            ]}
        }]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let mut session = EditSession::new(Project::read_with_assets(&path, bytes.as_slice())?);
    let asset = AssetId::parse("anim/root-stride")?;
    let assign = |playback| {
        workshop_property(
            &["rig"],
            EntityPropertyEdit::Visual {
                value: Some(EntityVisual::Skinned {
                    asset: asset.clone(),
                    playback,
                    markers: Vec::new(),
                }),
            },
        )
    };
    let original = session.manifest_json()?;
    let mut invalid = AnimationPlayback {
        clip: u16::MAX,
        ..Default::default()
    };
    let error = session.execute(assign(invalid)).unwrap_err();
    assert!(
        format!("{error:#}").contains("references a missing clip"),
        "{error:#}"
    );
    invalid = AnimationPlayback {
        speed: -1.0,
        ..Default::default()
    };
    let error = session.execute(assign(invalid)).unwrap_err();
    assert!(
        format!("{error:#}").contains("animation speed"),
        "{error:#}"
    );
    assert!(session.project().animation_asset(&asset).is_none());
    assert_eq!(session.manifest_json()?, original);
    assert_eq!(session.revision(), 0);
    assert!(!session.can_undo());

    let mut crowded = manifest.clone();
    crowded["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .extend((0..111).map(|id| {
            serde_json::json!({
                "id": format!("cube-{id}"), "name": "Cube", "visual": {"type": "cube"}
            })
        }));
    crowded["scenes"][0]["geometry"]["particle_emitters"] =
        serde_json::json!({"cube-0":{"enabled":false}});
    let bytes = serde_json::to_vec(&crowded)?;
    let mut full = EditSession::new(Project::read_with_assets(&path, bytes.as_slice())?);
    let error = full.execute(assign(Default::default())).unwrap_err();
    assert!(
        format!("{error:#}").contains("vertex submission limit"),
        "{error:#}"
    );
    assert_eq!(full.revision(), 0);
    assert!(full.project().animation_asset(&asset).is_none());

    let mut manifest_only = EditSession::read_manifest(bytes.as_slice())?;
    let error = manifest_only
        .execute(assign(Default::default()))
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("manifest-only session"),
        "{error:#}"
    );
    let assign_default = serde_json::from_str(
        r#"{"command":"set_entity_property","scene":"entity-workshop","entities":["rig"],"property":{"field":"visual","value":{"type":"skinned","asset":"anim/root-stride"}}}"#,
    )?;
    session.execute(assign_default)?;
    let saved = session.manifest_json()?;
    assert!(session.project().animation_asset(&asset).is_some());
    assert_eq!(session.inspect_scene("entity-workshop")?.assets, [&asset]);
    let read = Project::read_with_assets(&path, saved.as_slice())?;
    assert!(read.animation_asset(&asset).is_some());
    let visual = Some(EntityVisual::Skinned {
        asset,
        playback: Default::default(),
        markers: Vec::new(),
    });
    assert_eq!(
        read.scenes[0].entities().unwrap().entities[0].visual,
        visual
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::SetEntityVisual {
        scene: "entity-workshop".into(),
        entity: "rig".into(),
        visual: Some(EntityVisual::Cube),
    })?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, saved);

    let clipboard = session.copy_entities("entity-workshop", &["rig".into()])?;
    let clipboard = crate::EntityClipboard::from_text(&clipboard.to_text()?)?;
    session.execute(EditCommand::DuplicateEntities {
        scene: "entity-workshop".into(),
        entities: vec!["rig".into()],
    })?;
    let scene = session
        .inspect_scene("entity-workshop")?
        .scene
        .entities()
        .unwrap();
    assert_eq!(scene.entities.len(), 2);
    assert!(scene.entities.iter().all(|row| row.visual == visual));

    let paste = EditCommand::PasteEntities {
        scene: "entity-workshop".into(),
        parent: None,
        clipboard: Box::new(clipboard),
    };
    let mut copied = EditSession::new(Project::read_with_assets(&path, original.as_slice())?);
    copied.execute(paste.clone())?;
    let scene = copied
        .inspect_scene("entity-workshop")?
        .scene
        .entities()
        .unwrap();
    assert_eq!(scene.entities.len(), 2);
    assert_eq!(scene.entities[1].visual, visual);
    let mut manifest_only = EditSession::read_manifest(original.as_slice())?;
    let error = manifest_only.execute(paste).unwrap_err();
    assert!(
        format!("{error:#}").contains("unknown animation asset"),
        "{error:#}"
    );
    assert_eq!(manifest_only.manifest_json()?, original);
    assert!(!manifest_only.can_undo());
    Ok(())
}
