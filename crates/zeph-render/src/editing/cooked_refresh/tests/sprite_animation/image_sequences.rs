use crate::{EntityClipboard, PrefabDefinition};

use super::*;

const WALK_A: &str = "texture/walk-a";
const WALK_B: &str = "texture/walk-b";

fn sequence() -> Result<SpriteAnimation> {
    let frames = [WALK_A, WALK_B]
        .into_iter()
        .map(|id| {
            Ok(SpriteAnimationFrame::Image {
                texture: AssetId::parse(id)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(SpriteAnimation {
        initial: "Walk".into(),
        clips: vec![SpriteAnimationClip {
            name: "Walk".into(),
            fps: 8.0,
            frames,
        }],
    })
}

fn sprite(clips: Option<&SpriteAnimation>) -> Value {
    let mut entity = json!({
        "id":"art",
        "name":"Art",
        "visual":{"type":"sprite", "texture":TEXTURE, "size":[1,1]}
    });
    if let Some(clips) = clips {
        entity["components"] =
            json!([{"type":"zeph/sprite-animation", "version":1, "fields":clips}]);
    }
    entity
}

#[test]
fn sprite_image_sequence_linked_edit_and_clipboard_load_only_required_textures() -> Result<()> {
    let fixture = Fixture::new()?;
    let target_fixture = Fixture::new()?;
    let project = |fixture: &Fixture, placed: bool| -> Result<EditSession> {
        let geometry = if placed {
            json!({
                "type":"entities",
                "entities":[{"id":"sign", "name":"Sign"}],
                "prefab_instances":[{"anchor":"sign", "prefab":"sign"}]
            })
        } else {
            json!({"type":"entities", "entities":[]})
        };
        let manifest = json!({
            "version":1, "title":"Sequences", "default_scene":"world",
            "scenes":[scene("world", geometry)],
            "prefabs":{"sign":{"version":1, "entities":[sprite(None)]}}
        });
        let path = fixture.0.path().join(PROJECT_MANIFEST);
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        EditSession::load_manifest(&path)
    };
    let mut source = project(&fixture, true)?;
    let art = source.project().scenes[0].entities().unwrap().entities[1]
        .id
        .clone();
    let sequence = sequence()?;
    let apply = || {
        entity_edit(
            &art,
            EntityPropertyEdit::SpriteAnimation {
                value: Some(Box::new(sequence.clone())),
            },
        )
    };
    let original = source.manifest_json()?;
    let walk_a = AssetId::parse(WALK_A)?;
    write_texture(&fixture, WALK_A, [8, 12])?;
    let error = source.execute(apply()).unwrap_err();
    assert!(format!("{error:#}").contains("cooked asset texture/walk-b is missing"));
    fixture.copy("mesh/beacon", WALK_B)?;
    let error = source.execute(apply()).unwrap_err();
    assert!(format!("{error:#}").contains("asset texture/walk-b is not a texture"));
    assert_eq!(source.project().texture_dimensions(&walk_a), None);
    assert_eq!(source.manifest_json()?, original);
    assert!(!source.can_undo());

    write_texture(&fixture, WALK_B, [12, 8])?;
    source.execute(apply())?;
    let edited = source.manifest_json()?;
    let reopened = Project::read_with_assets(fixture.0.path(), edited.as_slice())?;
    let member = &reopened.scenes[0].entities().unwrap().entities[1];
    assert_eq!(member.components.sprite_animation(), Some(&sequence));
    assert_eq!(reopened.texture_dimensions(&walk_a), Some([8, 12]));

    let clipboard = source.copy_entities("world", &["sign".into()])?.to_text()?;
    let paste = || -> Result<EditCommand> {
        Ok(EditCommand::PasteEntities {
            scene: "world".into(),
            parent: None,
            clipboard: Box::new(EntityClipboard::from_text(&clipboard)?),
        })
    };
    let mut target = project(&target_fixture, false)?;
    let original = target.manifest_json()?;
    let error = target.execute(paste()?).unwrap_err();
    assert!(format!("{error:#}").contains("cooked asset texture/walk-a is missing"));
    assert_eq!(target.manifest_json()?, original);
    assert!(!target.can_undo());
    write_texture(&target_fixture, WALK_A, [8, 12])?;
    write_texture(&target_fixture, WALK_B, [12, 8])?;
    target.execute(paste()?)?;
    let pasted = target.manifest_json()?;
    target.execute(EditCommand::Undo {})?;
    assert_eq!(target.manifest_json()?, original);
    target.execute(EditCommand::Redo {})?;
    assert_eq!(target.manifest_json()?, pasted);
    let members = target.project().scenes[0].entities().unwrap();
    assert!(members.prefab_member(&art).is_some());
    assert_eq!(
        members.entities[1].components.sprite_animation(),
        Some(&sequence)
    );
    Ok(())
}

#[test]
fn sprite_image_sequence_refresh_preserves_prefab_only_textures_through_history() -> Result<()> {
    let fixture = Fixture::new()?;
    write_texture(&fixture, WALK_A, [8, 8])?;
    let mut session = fixture.session(
        vec![scene("world", json!({"type":"entities", "entities":[]}))],
        json!({}),
    )?;
    let define = EditCommand::DefinePrefab {
        prefab: "walking-sign".into(),
        definition: serde_json::from_value::<PrefabDefinition>(json!({
            "version":1, "entities":[sprite(Some(&sequence()?))]
        }))?,
    };
    let original = session.manifest_json()?;
    let error = session.execute(define.clone()).unwrap_err();
    assert!(format!("{error:#}").contains("cooked asset texture/walk-b is missing"));
    assert_eq!(session.manifest_json()?, original);
    write_texture(&fixture, WALK_B, [8, 8])?;
    session.execute(define)?;
    assert_eq!(
        session
            .project()
            .cooked_asset_ids()
            .map(AssetId::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([TEXTURE, WALK_A, WALK_B])
    );
    session.execute(EditCommand::Undo {})?;
    let walk_a = AssetId::parse(WALK_A)?;
    assert!(session.project().cooked_asset_ids().next().is_none());
    fixture.copy("mesh/beacon", WALK_A)?;
    let error = session
        .apply_cooked_refresh(fixture.load(&[WALK_A])?)
        .unwrap_err();
    assert!(format!("{error:#}").contains("asset texture/walk-a is not a texture"));
    assert_eq!(session.project().texture_dimensions(&walk_a), Some([8, 8]));
    assert_eq!(session.manifest_json()?, original);

    write_texture(&fixture, WALK_A, [4, 10])?;
    assert!(session.apply_cooked_refresh(fixture.load(&[WALK_A])?)?);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project().texture_dimensions(&walk_a), Some([4, 10]));
    let reopened =
        Project::read_with_assets(fixture.0.path(), session.manifest_json()?.as_slice())?;
    assert_eq!(reopened.texture_dimensions(&walk_a), Some([4, 10]));
    Ok(())
}
