use glam::{Mat4, Vec3};
use zeph_asset::{AnimationClip, MeshMaterial, MeshVertex, SkeletonJoint, SkinVertex};

use super::*;
use crate::{
    AnimationState, AnimationStateMachine, CharacterFacing, CharacterSettings, EntityVisual,
    editing::{EntityPropertyEdit, ReparentMode},
};

pub(super) fn write_skin(fixture: &Fixture, id: &str, left_ankle: &str) -> Result<()> {
    write_skin_with_clips(fixture, id, left_ankle, [("Idle", 1.0), ("Walk", 1.0)])
}

pub(super) fn write_skin_with_clips(
    fixture: &Fixture,
    id: &str,
    left_ankle: &str,
    clips: [(&str, f32); 2],
) -> Result<()> {
    let parents = [None, Some(0), Some(1), Some(2), Some(0), Some(4), Some(5)];
    let offsets = [
        [0.0, 1.0, 0.0],
        [-0.2, 0.0, 0.0],
        [0.0, -0.5, 0.0],
        [0.0, -0.5, 0.0],
        [0.2, 0.0, 0.0],
        [0.0, -0.5, 0.0],
        [0.0, -0.5, 0.0],
    ];
    let mut positions = [Vec3::ZERO; 7];
    let joints = parents
        .into_iter()
        .zip(offsets)
        .enumerate()
        .map(|(index, (parent, translation))| {
            positions[index] = parent.map_or(Vec3::ZERO, |parent| positions[usize::from(parent)])
                + Vec3::from_array(translation);
            SkeletonJoint {
                parent,
                rest: zeph_asset::JointTransform {
                    translation,
                    ..Default::default()
                },
            }
        })
        .collect();
    let names = [
        "pelvis", "hip_l", "knee_l", left_ankle, "hip_r", "knee_r", "foot_r",
    ];
    let skin = SkinAsset::new_imported(
        joints,
        clips
            .iter()
            .map(|&(_, duration)| AnimationClip {
                duration,
                tracks: vec![Vec::new(); 7],
            })
            .collect(),
        [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]
            .into_iter()
            .map(|position| SkinVertex {
                vertex: MeshVertex {
                    position,
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                    color: [1.0; 4],
                },
                joints: [0; 4],
                weights: [1.0, 0.0, 0.0, 0.0],
            })
            .collect(),
        vec![0, 1, 2],
        MeshMaterial {
            metallic: 0.0,
            roughness: 1.0,
        },
        positions
            .map(|position| Mat4::from_translation(-position).to_cols_array_2d())
            .to_vec(),
        clips.iter().map(|&(name, _)| name.into()).collect(),
    )?
    .with_joint_names(names.map(|name| Some(name.into())).to_vec())?;
    let id = AssetId::parse(id)?;
    fixture.write(
        &id,
        encode(
            &id,
            AssetKind::Animation,
            skin.schema_version(),
            &[],
            &skin.encode_payload(),
        )?,
    )
}

fn world(character: Value) -> Value {
    scene(
        "world",
        json!({
            "type": "entities",
            "entities": [
                {"id": "actor", "name": "Actor"},
                {"id": "body", "name": "Body", "parent": "actor",
                 "visual": {"type": "skinned", "asset": ANIMATION}},
                {"id": "alternate", "name": "Alternate", "parent": "actor",
                 "visual": {"type": "skinned", "asset": ANIMATION}},
            ],
            "character": character,
        }),
    )
}

fn joints() -> Value {
    json!({"pelvis": "pelvis", "left_ankle": "foot_l", "right_ankle": "foot_r"})
}

fn character(session: &EditSession) -> &CharacterSettings {
    session.project().scenes[0].character().unwrap()
}

fn set_character(session: &mut EditSession, config: CharacterSettings) -> Result<()> {
    session.execute(EditCommand::SetCharacter {
        scene: "world".into(),
        character: Some(Box::new(config)),
    })
}

#[test]
fn legacy_foot_placement_survives_conversion_and_visual_history() -> Result<()> {
    let fixture = Fixture::new()?;
    write_skin(&fixture, ANIMATION, "foot_l")?;
    let replacement = "anim/replacement";
    write_skin(&fixture, replacement, "renamed")?;
    let mut session = fixture.session(
        vec![world(json!({
            "actor": "actor",
            "colliders": [],
            "locomotion": {
                "visual": "body", "idle": "Idle", "walk": "Walk", "foot_placement": joints(),
            },
        }))],
        json!({}),
    )?;
    let original = session.manifest_json()?;
    assert!(character(&session).foot_placement.is_none());
    assert_eq!(
        character(&session).resolved_foot_placement().unwrap().0,
        "body"
    );
    let expected_joints = character(&session)
        .resolved_foot_placement()
        .unwrap()
        .1
        .clone();
    session.execute(EditCommand::SetEntityProperty {
        scene: "world".into(),
        entities: vec!["body".into()],
        property: EntityPropertyEdit::ReplaceLocomotionWithAnimationStateMachine {
            value: Box::new(AnimationStateMachine {
                initial: "Rest".into(),
                inputs: Default::default(),
                states: vec![AnimationState {
                    name: "Rest".into(),
                    clip: "Idle".into(),
                    looping: true,
                    playback_speed: 1.0,
                }],
                transitions: Vec::new(),
            }),
        },
    })?;
    let converted = session.manifest_json()?;
    assert!(character(&session).locomotion.is_none());
    assert_eq!(character(&session).facing, Some(CharacterFacing::Movement));
    assert_eq!(
        character(&session).resolved_foot_placement(),
        Some(("body", &expected_joints))
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, converted);

    let revision = session.revision();
    let error = session
        .execute(EditCommand::ReparentEntity {
            scene: "world".into(),
            entity: "body".into(),
            parent: None,
            mode: ReparentMode::KeepWorld,
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("owned by the Character Controller"));
    let replacement = AssetId::parse(replacement)?;
    let error = session
        .execute(EditCommand::SetEntityVisual {
            scene: "world".into(),
            entity: "body".into(),
            visual: Some(EntityVisual::Skinned {
                asset: replacement.clone(),
                playback: AnimationPlayback::default(),
                markers: Vec::new(),
            }),
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("missing or ambiguous ankle joint"));
    assert!(session.project().animation_asset(&replacement).is_none());
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, converted);

    session.execute(EditCommand::DeleteEntity {
        scene: "world".into(),
        entity: "body".into(),
    })?;
    assert!(character(&session).resolved_foot_placement().is_none());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, converted);
    session.execute(EditCommand::Redo {})?;
    assert!(character(&session).resolved_foot_placement().is_none());
    Ok(())
}

#[test]
fn foot_placement_checks_incompatible_recook_in_current_undo_and_redo_states() -> Result<()> {
    let fixture = Fixture::new()?;
    write_skin(&fixture, ANIMATION, "foot_l")?;
    let mut session = fixture.session(
        vec![world(json!({"actor": "actor", "colliders": []}))],
        json!({}),
    )?;
    let mut enabled = character(&session).clone();
    enabled.set_foot_placement(Some(Box::new(serde_json::from_value(
        json!({"visual": "body", "joints": joints()}),
    )?)));
    set_character(&mut session, enabled)?;
    write_skin(&fixture, ANIMATION, "renamed")?;
    let reject_refresh = |session: &mut EditSession, history: Option<&str>| -> Result<()> {
        let revision = session.revision();
        let before = session.manifest_json()?;
        let error = session
            .apply_cooked_refresh(fixture.load(&[ANIMATION])?)
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("Foot Placement on \"body\""));
        assert!(message.contains("missing or ambiguous ankle joint"));
        if let Some(history) = history {
            assert!(message.contains(history), "{message}");
        }
        let id = AssetId::parse(ANIMATION)?;
        assert_eq!(
            session
                .project()
                .animation_asset(&id)
                .unwrap()
                .joint_name(3),
            Some("foot_l"),
        );
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, before);
        Ok(())
    };
    reject_refresh(&mut session, None)?;
    session.execute(EditCommand::Undo {})?;
    reject_refresh(&mut session, Some("redo entry"))?;
    session.execute(EditCommand::Redo {})?;
    let mut disabled = character(&session).clone();
    disabled.set_foot_placement(None);
    set_character(&mut session, disabled)?;
    reject_refresh(&mut session, Some("undo entry"))?;
    session.execute(EditCommand::Undo {})?;
    assert!(character(&session).resolved_foot_placement().is_some());
    Ok(())
}

#[test]
fn deleting_the_explicit_foot_visual_clears_the_legacy_fallback() -> Result<()> {
    let fixture = Fixture::new()?;
    write_skin(&fixture, ANIMATION, "foot_l")?;
    let mut stale = joints();
    stale["left_ankle"] = json!("missing");
    let mut session = fixture.session(
        vec![world(json!({
            "actor": "actor", "colliders": [],
            "locomotion": {
                "visual": "body", "idle": "Idle", "walk": "Walk", "foot_placement": stale,
            },
            "foot_placement": {"visual": "alternate", "joints": joints()},
        }))],
        json!({}),
    )?;
    let original = session.manifest_json()?;
    assert_eq!(
        character(&session).resolved_foot_placement().unwrap().0,
        "alternate",
    );
    session.execute(EditCommand::DeleteEntity {
        scene: "world".into(),
        entity: "alternate".into(),
    })?;
    assert!(character(&session).locomotion.is_some());
    assert!(character(&session).resolved_foot_placement().is_none());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    Ok(())
}
