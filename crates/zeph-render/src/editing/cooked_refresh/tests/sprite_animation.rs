use crate::{
    AnimationCondition, AnimationState, AnimationStateMachine, AnimationTransition, EntityVisual,
    SpriteAnimation, SpriteAnimationClip, SpriteAnimationFrame, editing::EntityPropertyEdit,
};

use super::*;

mod image_sequences;

fn write_texture(fixture: &Fixture, id: &str, dimensions: [u32; 2]) -> Result<()> {
    let id = AssetId::parse(id)?;
    fixture.write(
        &id,
        encode(
            &id,
            AssetKind::Texture,
            Texture::SCHEMA_VERSION,
            &[],
            &one_mip_atlas(dimensions, 255),
        )?,
    )
}

fn entity_edit(entity: &str, property: EntityPropertyEdit) -> EditCommand {
    EditCommand::SetEntityProperty {
        scene: "world".into(),
        entities: vec![entity.into()],
        property,
    }
}

fn clips() -> SpriteAnimation {
    SpriteAnimation {
        initial: "Stand".into(),
        clips: vec![SpriteAnimationClip {
            name: "Stand".into(),
            fps: 8.0,
            frames: vec![
                SpriteAnimationFrame::Atlas([0, 0, 8, 8]),
                SpriteAnimationFrame::Atlas([8, 8, 8, 8]),
            ],
        }],
    }
}

#[test]
fn sprite_animation_edit_validates_linked_graph_and_pending_texture() -> Result<()> {
    let fixture = Fixture::new()?;
    write_texture(&fixture, TEXTURE, [16, 16])?;
    let smaller = "texture/smaller";
    write_texture(&fixture, smaller, [8, 8])?;
    let manifest = json!({
        "version": 1, "title": "Sprites", "default_scene": "world",
        "scenes": [scene("world", json!({
            "type": "entities",
            "entities": [{"id":"placed", "name":"Placed"}],
            "prefab_instances": [{"anchor":"placed", "prefab":"sign"}]
        }))],
        "prefabs": {"sign":{"version":1, "entities":[
            {"id":"art", "name":"Art", "visual":{"type":"sprite", "texture":TEXTURE, "size":[1,1]}}
        ]}}
    });
    let path = fixture.0.path().join(PROJECT_MANIFEST);
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    let mut session = EditSession::load_manifest(&path)?;
    let linked = &session.project().scenes[0].entities().unwrap().entities[1];
    let id = linked.id.clone();
    assert!(
        session.project().scenes[0]
            .entities()
            .unwrap()
            .prefab_member(&id)
            .is_some()
    );
    let original = session.manifest_json()?;
    let animation = clips();
    let set_animation = |value| entity_edit(&id, EntityPropertyEdit::SpriteAnimation { value });
    let mut invalid = animation.clone();
    invalid.clips[0].fps = f32::NAN;
    let error = session
        .execute(set_animation(Some(Box::new(invalid))))
        .unwrap_err();
    assert!(format!("{error:#}").contains("FPS must be finite and positive"));
    let mut invalid = animation.clone();
    invalid.clips[0].frames[0] = SpriteAnimationFrame::Atlas([u32::MAX, 0, 8, 8]);
    assert!(
        session
            .execute(set_animation(Some(Box::new(invalid))))
            .is_err()
    );
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());
    session.execute(set_animation(Some(Box::new(animation.clone()))))?;
    let animated = session.manifest_json()?;
    let smaller = AssetId::parse(smaller)?;
    assert_eq!(session.project().texture_dimensions(&smaller), None);
    let error = session
        .execute(entity_edit(
            &id,
            EntityPropertyEdit::Visual {
                value: Some(EntityVisual::Sprite {
                    texture: smaller.clone(),
                    size: [1.0; 2],
                    facing: Default::default(),
                }),
            },
        ))
        .unwrap_err();
    assert!(format!("{error:#}").contains("fit the 8x8 texture"));
    assert_eq!(session.project().texture_dimensions(&smaller), None);
    assert_eq!(session.manifest_json()?, animated);

    let mut machine = AnimationStateMachine {
        initial: "Idle".into(),
        inputs: Default::default(),
        states: vec![AnimationState {
            name: "Idle".into(),
            clip: "Missing".into(),
            looping: false,
            playback_speed: 1.0,
        }],
        transitions: vec![AnimationTransition {
            from: "Idle".into(),
            to: "Idle".into(),
            when: AnimationCondition::Finished,
            also: Vec::new(),
            blend_seconds: 0.2,
        }],
    };
    let set_machine = |machine: &AnimationStateMachine| {
        entity_edit(
            &id,
            EntityPropertyEdit::AnimationStateMachine {
                value: Some(Box::new(machine.clone())),
            },
        )
    };
    let error = session.execute(set_machine(&machine)).unwrap_err();
    assert!(format!("{error:#}").contains("missing sprite clip"));
    machine.states[0].clip = "Stand".into();
    let error = session.execute(set_machine(&machine)).unwrap_err();
    assert!(format!("{error:#}").contains("zero blend durations"));
    assert_eq!(session.manifest_json()?, animated);
    machine.transitions[0].blend_seconds = 0.0;
    session.execute(set_machine(&machine))?;
    assert!(session.execute(set_animation(None)).is_err());
    let edited = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, animated);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, edited);

    let reopened = Project::read_with_assets(fixture.0.path(), edited.as_slice())?;
    let linked = &reopened.scenes[0].entities().unwrap().entities[1];
    assert_eq!(linked.id, id);
    assert_eq!(linked.components.sprite_animation(), Some(&animation));
    assert_eq!(linked.components.animation_state_machine(), Some(&machine));
    assert_eq!(
        reopened
            .cooked_asset_ids()
            .map(AssetId::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([TEXTURE])
    );
    Ok(())
}

#[test]
fn sprite_animation_recook_rejects_shrinking_frames_in_current_undo_and_redo_states() -> Result<()>
{
    let fixture = Fixture::new()?;
    write_texture(&fixture, TEXTURE, [16, 16])?;
    let mut session = fixture.session(
        vec![scene("world", json!({
            "type": "entities", "entities": [{
                "id":"art", "name":"Art", "visual":{"type":"sprite", "texture":TEXTURE, "size":[1,1]}
            }]
        }))],
        json!({}),
    )?;
    let set_animation = |value| entity_edit("art", EntityPropertyEdit::SpriteAnimation { value });
    session.execute(set_animation(Some(Box::new(clips()))))?;
    write_texture(&fixture, TEXTURE, [15, 16])?;
    let texture = AssetId::parse(TEXTURE)?;
    let reject = |session: &mut EditSession, expected: &str| -> Result<()> {
        let before = session.manifest_json()?;
        let error = session
            .apply_cooked_refresh(fixture.load(&[TEXTURE])?)
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains("fit the 15x16 texture") && message.contains(expected),
            "{message}"
        );
        assert_eq!(
            session.project().texture_dimensions(&texture),
            Some([16, 16])
        );
        assert_eq!(session.manifest_json()?, before);
        Ok(())
    };
    reject(&mut session, "scene \"world\"")?;
    session.execute(EditCommand::Undo {})?;
    reject(&mut session, "redo entry")?;
    session.execute(EditCommand::Redo {})?;
    session.execute(set_animation(None))?;
    reject(&mut session, "undo entry")?;

    write_texture(&fixture, TEXTURE, [17, 16])?;
    assert!(session.apply_cooked_refresh(fixture.load(&[TEXTURE])?)?);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(
        session.project().texture_dimensions(&texture),
        Some([17, 16])
    );
    assert_eq!(
        session.project().scenes[0].entities().unwrap().entities[0]
            .components
            .sprite_animation(),
        Some(&clips())
    );
    Ok(())
}

#[test]
fn sprite_animation_unplaced_prefab_validates_cooked_texture() -> Result<()> {
    let fixture = Fixture::new()?;
    write_texture(&fixture, TEXTURE, [16, 16])?;
    let manifest = json!({
        "version": 1, "title": "Sprites", "default_scene": "world",
        "scenes": [scene("world", json!({"type":"entities", "entities":[]}))],
        "prefabs": {"sign":{"version":1, "entities":[
            {"id":"art", "name":"Art", "visual":{"type":"sprite", "texture":TEXTURE, "size":[1,1]},
                "components":[{"type":"zeph/sprite-animation", "version":1, "fields":clips()}]}
        ]}}
    });
    let path = fixture.0.path().join(PROJECT_MANIFEST);
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    let mut session = EditSession::load_manifest(&path)?;
    write_texture(&fixture, TEXTURE, [8, 8])?;
    let error = session
        .apply_cooked_refresh(fixture.load(&[TEXTURE])?)
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("prefab \"sign\"") && message.contains("fit the 8x8 texture"),
        "{message}"
    );
    assert_eq!(
        session
            .project()
            .texture_dimensions(&AssetId::parse(TEXTURE)?),
        Some([16, 16])
    );
    let error = EditSession::load_manifest(&path).err().unwrap();
    assert!(format!("{error:#}").contains("fit the 8x8 texture"));
    Ok(())
}
