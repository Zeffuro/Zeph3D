use std::path::Path;

use super::*;

#[test]
fn duplicates_keep_prefab_links_overrides_and_identity_mappings() -> Result<()> {
    let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&showcase)?;
    let scene = "prefab-workshop";
    let original = session.manifest_json()?;
    let duplicate = |ids: &[&str]| EditCommand::DuplicateEntities {
        scene: scene.into(),
        entities: ids.iter().map(|id| (*id).into()).collect(),
    };
    for targets in [&[][..], &["missing"], &["right-display", "right-display"]] {
        assert!(session.execute(duplicate(targets)).is_err());
        assert_eq!(session.manifest_json()?, original);
        assert!(!session.can_undo());
    }

    session.execute(duplicate(&["right-display"]))?;
    let copied = session.inspect_scene(scene)?.scene.entities().unwrap();
    let source = copied
        .prefab_instances
        .iter()
        .find(|row| row.anchor == "right-display")
        .unwrap();
    let target = copied
        .prefab_instances
        .iter()
        .find(|row| row.anchor == "right-display-copy")
        .unwrap();
    assert_eq!(target.overrides, source.overrides);
    assert_eq!(target.prefab, source.prefab);
    let members = |anchor: &str| {
        copied
            .entities
            .iter()
            .filter_map(|row| {
                let member = copied.prefab_member(&row.id)?;
                (member.anchor == anchor).then_some((member.source.as_str(), row))
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = members("right-display");
    let after = members("right-display-copy");
    assert!(!before.is_empty());
    assert_eq!(before.len(), after.len());
    for (path, row) in before {
        let clone = after[path];
        assert_ne!(row.id, clone.id);
        assert_eq!(row.transform, clone.transform);
        assert_eq!(row.visual, clone.visual);
    }
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(reopened.manifest_json()?, saved);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}
