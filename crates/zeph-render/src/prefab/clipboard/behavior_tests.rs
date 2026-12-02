use serde_json::{Value, json};

use super::*;

fn project(title: &str, state: Option<&str>, bound: bool) -> Result<Project> {
    let mut entity = json!({"id":"guard", "name":"Guard"});
    if bound {
        entity["components"] = json!([{
            "type":BEHAVIOR_STATE_MACHINE_ID, "version":1,
            "fields":{"graph":"behavior-graph/guard"}
        }]);
    }
    let graphs = state.map_or_else(
        || json!({}),
        |state| json!({"behavior-graph/guard":{"initial":state,"states":[{"name":state}]}}),
    );
    let manifest = json!({
        "version":1, "title":title, "default_scene":"main",
        "behavior_graphs":graphs,
        "scenes":[{
            "id":"main", "title":"Main", "background":[0,0,0],
            "geometry":{"type":"entities", "entities":[entity]}
        }]
    });
    Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

#[test]
fn shared_gameplay_graph_paste_requires_matching_cross_project_definition() -> Result<()> {
    let source = project("Source", Some("Patrol"), true)?;
    let copy = EntityClipboard::capture(
        &source,
        source.scenes[0].entities().unwrap(),
        &["guard".into()],
    )?;
    let copy = EntityClipboard::from_text(&copy.to_text()?)?;
    let id = AssetId::parse("behavior-graph/guard")?;
    assert_eq!(
        copy.dependencies.behavior_graphs[&id],
        fingerprint(&source.behavior_graphs()[&id])?
    );

    let matching = project("Matching destination", Some("Patrol"), false)?;
    let mut draft = EntityScene::default();
    copy.clone().insert(&matching, &mut draft, None)?;
    assert_eq!(
        draft.entities[0]
            .components
            .behavior_graph_binding()
            .unwrap()
            .graph,
        id
    );

    let before = draft.clone();
    for (state, expected) in [
        (Some("Standby"), "different gameplay graph definitions"),
        (None, "missing gameplay graph behavior-graph/guard"),
    ] {
        let destination = project("Different destination", state, false)?;
        let error = copy
            .clone()
            .insert(&destination, &mut draft, None)
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert_eq!(draft, before);
    }

    let mut without_fingerprint = copy;
    without_fingerprint.dependencies.behavior_graphs.clear();
    let error = without_fingerprint
        .insert(&matching, &mut draft, None)
        .unwrap_err();
    assert!(format!("{error:#}").contains("different gameplay graph definitions"));
    assert_eq!(draft, before);
    Ok(())
}

#[test]
fn clipboard_without_gameplay_graph_dependencies_keeps_version_one_format() -> Result<()> {
    let project = project("Legacy", None, false)?;
    let copy = EntityClipboard::capture(
        &project,
        project.scenes[0].entities().unwrap(),
        &["guard".into()],
    )?;
    let text = copy.to_text()?;
    let json: Value = serde_json::from_str(text.strip_prefix(HEADER).unwrap())?;
    assert_eq!(json["version"], 1);
    assert!(json["dependencies"].get("behavior_graphs").is_none());
    let mut draft = EntityScene::default();
    EntityClipboard::from_text(&text)?.insert(&project, &mut draft, None)?;
    assert_eq!(draft.entities.len(), 1);
    Ok(())
}
