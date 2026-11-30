use super::*;
use crate::editing::{EditCommand, EditSession};

fn project(catalog: &str) -> Result<Project> {
    let document = format!(
        r#"{{"version":1,"title":"Briefing","default_scene":"relay",
             "scenes":[{{"id":"relay","title":"Relay","background":[0,0,0],
                        "geometry":{{"type":"entities","entities":[]}}}}]
             {catalog}}}"#
    );
    Project::read_manifest(document.as_bytes())
}

#[test]
fn manifest_rejects_duplicate_and_dangling_catalog_records() {
    let duplicate =
        r#", "gameplay_catalog":{"items":{"fuse":{"name":"One"},"fuse":{"name":"Two"}}}"#;
    let error = project(duplicate).unwrap_err();
    assert!(format!("{error:#}").contains("duplicate"));

    let missing = r#", "gameplay_catalog":{"quests":{"relay":{"title":"Relay",
        "objective":"Restore power","required_item":"fuse"}}}"#;
    let error = format!("{:#}", project(missing).unwrap_err());
    assert!(
        error.contains("required_item") && error.contains("fuse"),
        "{error}"
    );

    let unknown = r#", "gameplay_catalog":{"dialogues":{"brief":{"speaker":"Engineer",
        "text":"Check the panel","side_effect":"grant"}}}"#;
    assert!(format!("{:#}", project(unknown).unwrap_err()).contains("side_effect"));
}

#[test]
fn catalog_edits_keep_legacy_manifests_and_undo_roundtrips() -> Result<()> {
    let base = project("")?;
    assert!(
        serde_json::to_value(&base)?
            .get("gameplay_catalog")
            .is_none()
    );
    let catalog = project(r#", "gameplay_catalog":{
        "items":{"fuse":{"name":"Spare fuse"}},
        "quests":{"relay":{"title":"Relay","objective":"Restore power","required_item":"fuse","dialogue":"brief"}},
        "dialogues":{
            "brief":{"speaker":"Engineer","text":"Check the panel","next":"panel","choices":[
                {"id":"yes","label":"Check the panel","next":"panel"},
                {"id":"again","label":"Repeat the briefing","next":"brief"}]},
            "panel":{"speaker":"Engineer","text":"The panel is open."}
        }
    }"#)?.gameplay_catalog().clone();
    assert_eq!(catalog.dialogues()["brief"].choices[0].id, "yes");
    assert_eq!(catalog.dialogues()["brief"].next.as_deref(), Some("panel"));
    assert!(catalog.dialogues()["panel"].choices.is_empty());
    let base_json = serde_json::to_vec(&base)?;
    let mut session = EditSession::read_manifest(base_json.as_slice())?;
    session.execute(EditCommand::SetGameplayCatalog {
        catalog: catalog.clone(),
    })?;
    assert_eq!(session.inspect().gameplay_catalog, &catalog);
    let saved = serde_json::to_vec(session.project())?;
    assert_eq!(
        Project::read_manifest(saved.as_slice())?.gameplay_catalog(),
        &catalog
    );
    session.execute(EditCommand::Undo {})?;
    assert!(session.project().gameplay_catalog().is_empty());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.project().gameplay_catalog(), &catalog);
    Ok(())
}

#[test]
fn catalog_choice_targets_and_lengths_are_validated_in_manifests() {
    let missing = r#", "gameplay_catalog":{"dialogues":{"brief":{
        "speaker":"Engineer","text":"Check the panel","choices":[
            {"id":"yes","label":"Check the panel","next":"panel"}]}}}"#;
    let error = format!("{:#}", project(missing).unwrap_err());
    assert!(error.contains("choice \"yes\" next references missing record \"panel\""));

    let choice = r#"{"id":"yes","label":"Check the panel","next":"brief"}"#;
    let choices = [choice; crate::MAX_DIALOGUE_CHOICES + 1].join(",");
    let oversized = format!(
        r#", "gameplay_catalog":{{"dialogues":{{"brief":{{
                 "speaker":"Engineer","text":"Check the panel","choices":[{choices}]}}}}}}"#
    );
    let error = format!("{:#}", project(&oversized).unwrap_err());
    assert!(
        error.contains("list of up to 8 dialogue choices"),
        "{error}"
    );
}

#[test]
fn catalog_quest_stages_keep_order_and_reject_oversized_manifests() -> Result<()> {
    let row = r#"{"id":"repair","objective":"Repair the relay.","signal":"repaired"}"#;
    let first = r#"{"id":"find","objective":"Find the relay.","signal":"found"}"#;
    let quest = |stages| {
        format!(
            r#", "gameplay_catalog":{{"quests":{{"relay":{{"title":"Relay","objective":"Restore service","stages":[{stages}]}}}}}}"#
        )
    };
    let valid = project(&quest(format!("{first},{row}")))?;
    let saved = serde_json::to_vec(&valid)?;
    let reopened = Project::read_manifest(saved.as_slice())?;
    let stages = &reopened.gameplay_catalog().quests()["relay"].stages;
    assert_eq!(
        stages
            .iter()
            .map(|stage| stage.id.as_str())
            .collect::<Vec<_>>(),
        ["find", "repair"]
    );
    let oversized = quest([row; crate::MAX_QUEST_STAGES + 1].join(","));
    let error = format!("{:#}", project(&oversized).unwrap_err());
    assert!(error.contains("list of up to 16 quest stages"), "{error}");
    Ok(())
}
