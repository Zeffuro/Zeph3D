use super::{
    foot_placement::{write_skin, write_skin_with_clips},
    *,
};
use crate::{components::BONE_TRIGGER_3D_ID, editing::PropertyPatch};

#[test]
fn bone_trigger_authoring_and_recook_preserve_the_named_joint_and_window() -> Result<()> {
    let fixture = Fixture::new()?;
    write_skin(&fixture, ANIMATION, "foot_l")?;
    let mut session = fixture.session(
        vec![scene("world", json!({
            "type": "entities",
            "entities": [
                {"id": "root", "name": "Root"},
                {"id": "skin", "name": "Skin", "visual": {"type": "skinned", "asset": ANIMATION}},
                {"id": "trigger", "name": "Trigger", "parent": "skin"},
            ],
        }))],
        json!({}),
    )?;
    let initial = session.manifest_json()?;
    let patch = |session: &EditSession, entity, definition: Value| {
        serde_json::from_value::<PropertyPatch>(json!({
            "revision": session.revision(),
            "edits": [{"scene": "world", "entities": [entity], "component": BONE_TRIGGER_3D_ID,
                "present": true, "fields": {"definition": definition}}],
        }))
    };
    let timed = |clip, start_seconds, end_seconds| {
        json!({"joint": "foot_r", "window": { "clip": clip, "start_seconds": start_seconds,
            "end_seconds": end_seconds }})
    };
    for (entity, definition) in [
        ("root", json!({})),
        ("trigger", json!({"joint": 6})),
        ("trigger", json!({"joint": "missing"})),
        ("trigger", timed("walk", 0.125, 0.75)),
        ("trigger", timed("Walk", -0.125, 0.75)),
        ("trigger", timed("Walk", 0.75, 0.75)),
        ("trigger", timed("Walk", 0.125, 1.25)),
    ] {
        let invalid = patch(&session, entity, definition)?;
        assert!(session.apply_property_patch(invalid).is_err());
        assert_eq!(session.manifest_json()?, initial);
        assert!(!session.can_undo());
    }

    let attach = patch(&session, "trigger", timed("Walk", 0.125, 0.75))?;
    assert!(session.apply_property_patch(attach)?.changed);
    let authored = session.manifest_json()?;
    let enabled = |session: &EditSession| {
        let trigger = session.project().scenes[0].entities().unwrap().entities[2]
            .components
            .bone_trigger_3d()
            .unwrap();
        trigger.joint.as_deref() == Some("foot_r")
            && trigger.window.as_ref().is_some_and(|window| {
                window.clip == "Walk" && window.start_seconds == 0.125 && window.end_seconds == 0.75
            })
    };
    assert!(enabled(&session));
    write_skin(&fixture, ANIMATION, "left_renamed")?;
    assert!(session.apply_cooked_refresh(fixture.load(&[ANIMATION])?)?);
    assert_eq!(session.manifest_json()?, authored);

    for clips in [
        [("Idle", 1.0), ("Walk", 0.5)],
        [("Idle", 1.0), ("Pace", 1.0)],
        [("Walk", 1.0), ("Walk", 1.0)],
    ] {
        write_skin_with_clips(&fixture, ANIMATION, "left_renamed", clips)?;
        let error = session
            .apply_cooked_refresh(fixture.load(&[ANIMATION])?)
            .unwrap_err();
        assert!(format!("{error:#}").contains("needs a unique clip \"Walk\""));
        let current = session
            .project()
            .animation_asset(&AssetId::parse(ANIMATION)?)
            .unwrap();
        assert_eq!(current.clip_name(0), Some("Idle"));
        assert_eq!(current.clip_name(1), Some("Walk"));
        assert_eq!(current.clips()[1].duration, 1.0);
        assert_eq!(session.manifest_json()?, authored);
    }

    write_skin(&fixture, ANIMATION, "foot_r")?;
    let error = session
        .apply_cooked_refresh(fixture.load(&[ANIMATION])?)
        .unwrap_err();
    assert!(format!("{error:#}").contains("needs a unique joint \"foot_r\""));
    let id = AssetId::parse(ANIMATION)?;
    assert_eq!(
        session
            .project()
            .animation_asset(&id)
            .unwrap()
            .joint_name(3),
        Some("left_renamed")
    );
    assert!(enabled(&session));
    assert_eq!(session.manifest_json()?, authored);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    let error = session
        .apply_cooked_refresh(fixture.load(&[ANIMATION])?)
        .unwrap_err();
    assert!(format!("{error:#}").contains("redo entry"));
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, authored);

    write_skin(&fixture, ANIMATION, "left_renamed")?;
    let manifest = fixture.0.path().join(PROJECT_MANIFEST);
    fs::write(&manifest, authored)?;
    let mut restarted = EditSession::load_manifest(&manifest)?;
    assert!(enabled(&restarted));
    let always = patch(&restarted, "trigger", json!({"joint": "foot_r"}))?;
    assert!(restarted.apply_property_patch(always)?.changed);
    assert!(!std::str::from_utf8(&restarted.manifest_json()?)?.contains("\"window\""));
    restarted.execute(EditCommand::Undo {})?;
    assert!(enabled(&restarted));
    Ok(())
}

#[test]
fn bone_trigger_window_validates_an_unplaced_prefab_on_recook() -> Result<()> {
    let fixture = Fixture::new()?;
    write_skin(&fixture, ANIMATION, "foot_l")?;
    let manifest = json!({
        "version": 1, "title": "Timed prefab", "default_scene": "world",
        "scenes": [scene("world", json!({"type": "entities", "entities": []}))],
        "prefabs": {"timed-rig": {"version": 1, "entities": [
            {"id": "skin", "name": "Skin", "visual": {"type": "skinned", "asset": ANIMATION}},
            {"id": "trigger", "name": "Trigger", "parent": "skin", "components": [
                {"type": BONE_TRIGGER_3D_ID, "version": 1, "fields": {
                    "joint": "foot_r",
                    "window": {"clip": "Walk", "start_seconds": 0.125, "end_seconds": 0.75}
                }}
            ]}
        ]}}
    });
    let path = fixture.0.path().join(PROJECT_MANIFEST);
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    let mut session = EditSession::load_manifest(&path)?;
    write_skin_with_clips(
        &fixture,
        ANIMATION,
        "foot_l",
        [("Idle", 1.0), ("Walk", 0.5)],
    )?;
    let error = session
        .apply_cooked_refresh(fixture.load(&[ANIMATION])?)
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("prefab \"timed-rig\"") && message.contains("needs a unique clip"));
    Ok(())
}
