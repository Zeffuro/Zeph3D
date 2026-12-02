use std::{fs, path::Path, time::Duration};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use zeph_asset::AssetId;

use crate::{
    Project, SceneRenderer,
    components::{ComponentValue, LUAU_SCRIPT_ID},
    editing::{EditCommand, EditSession, EntityPropertyEdit},
    script_properties::override_key,
};

fn translation(renderer: &SceneRenderer, id: &str) -> [f32; 3] {
    renderer
        .authored_translations()
        .find(|(candidate, _)| *candidate == id)
        .unwrap()
        .1
}

#[test]
fn entity_luau_controls_rendered_outline_without_game_variables() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("highlight.luau"),
        r#"
        local step = 0
        return function(_, _, _, _, gameplay)
            step += 1
            local o = gameplay.outline
            if step == 1 then
                assert(not o.enabled and o.width == 3)
                return {}, {outline={enabled=true, width=6, color={r=.875,g=.25,b=.5}, pixelated=true}}
            elseif step == 2 then
                assert(o.enabled and o.pixelated and o.width == 6 and o.color.r == .875)
                return {}, {outline={on_hover=true}}
            elseif step == 3 then
                assert(o.on_hover)
                return {}, {outline={enabled=false, width=100}}
            end
            return {}
        end
    "#,
    )?;
    fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&json!({
            "version":1,"title":"Outline","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{
                "type":"entities","entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"},
                    "components":[{"type":"zeph/outline","version":1,"fields":{"enabled":false}},
                        {"type":"zeph/luau-script","version":1,"fields":{"source":"script/highlight"}}]}]}}]
        }))?,
    )?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let extent = zeph_rhi::Extent {
        width: 640,
        height: 480,
    };
    let drawn = |scene: &mut SceneRenderer, elapsed| -> Result<bool> {
        Ok(scene
            .frame_at_current_pose(&project, extent, elapsed)?
            .vertices
            .iter()
            .any(|v| v.color == [0.875, 0.25, 0.5, 1.0]))
    };
    assert!(!drawn(&mut scene, Duration::ZERO)?);
    assert!(drawn(&mut scene, Duration::from_millis(17))?);
    assert!(!drawn(&mut scene, Duration::from_millis(34))?);
    assert!(scene.uses_pointer_outlines());
    let point = scene
        .authored_pick_frame(extent)
        .unwrap()
        .view()
        .project([0.0; 3])
        .unwrap();
    scene.update_visual_pointer(extent, Some(point));
    assert!(drawn(&mut scene, Duration::from_millis(51))?);
    assert!(
        scene
            .entity_script_fault("actor")
            .unwrap()
            .contains("outline width")
    );
    assert!(!drawn(
        &mut SceneRenderer::authored(&project, 0)?,
        Duration::ZERO
    )?);
    Ok(())
}

#[test]
fn showcase_entity_luau_runs_isolated_only_in_play() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&path)?;
    let index = project.scene_index(Some("entity-script-workshop"))?;
    assert_eq!(
        project
            .script_asset_ids()
            .filter(|id| id.as_str() == "script/beacon-lift")
            .count(),
        1
    );
    let mut edit = SceneRenderer::authored(&project, index)?;
    let mut play = SceneRenderer::new(&project, index)?;
    for tick in 1..=60 {
        let elapsed = Duration::from_nanos((tick * 1_000_000_000_u64).div_ceil(60));
        edit.advance_simulation(elapsed)?;
        play.advance_simulation(elapsed)?;
    }
    let a = translation(&edit, "beacon");
    let b = translation(&edit, "marker");
    assert_eq!([a[1], b[1]], [0.4, 0.4]);
    assert!((translation(&play, "beacon")[1] - (0.4 + 0.65 * 1.0_f32.sin())).abs() < 1e-5);
    assert!((translation(&play, "marker")[1] - (0.4 - 0.35 * 1.0_f32.sin())).abs() < 1e-5);
    assert_eq!(
        translation(&play, "reference"),
        translation(&edit, "reference")
    );
    Ok(())
}

#[test]
fn entity_luau_reopens_edited_source_on_play_and_reports_faults_by_entity() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("assets/script/behavior.luau");
    fs::create_dir_all(source.parent().unwrap())?;
    fs::write(&source, "return function() return {{1,1,2,3}} end")?;
    fs::write(
        root.path().join("project.json"),
        br#"{
        "version":1,"title":"Script test","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"sample","name":"Sample",
                "visual":{"type":"cube"},"components":[{"type":"zeph/luau-script","version":1,
                    "fields":{"source":"script/behavior"}}]}]
        }}]}"#,
    )?;
    let project = Project::load(root.path())?;
    let elapsed = Duration::from_millis(17);
    let mut first = SceneRenderer::new(&project, 0)?;
    first.advance_simulation(elapsed)?;
    assert_eq!(translation(&first, "sample"), [1.0, 2.0, 3.0]);

    fs::write(&source, "return function() return {{2,4,5,6}} end")?;
    let mut second = SceneRenderer::new(&project, 0)?;
    second.advance_simulation(elapsed)?;
    assert_eq!(translation(&second, "sample"), [0.0; 3]);
    assert!(
        second
            .entity_script_fault("sample")
            .unwrap()
            .contains("actor 2")
    );
    assert!(first.entity_script_fault("sample").is_none());
    Ok(())
}

#[test]
fn luau_entity_property_passes_the_expanded_prefab_target_to_play() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Script reference test","default_scene":"lab",
        "prefabs":{
            "target":{"version":1,"entities":[{"id":"point","name":"Point"}]},
            "assembly":{"version":1,"instances":[{"anchor":"nested","prefab":"target"}],
                "entities":[{"id":"nested","name":"Nested"},{"id":"scripted","name":"Scripted",
                    "components":[{"type":"zeph/luau-script","version":1,"fields":{
                        "source":"script/target-check",
                        "script_property/script/target-check/target":{"type":"entity","value":"nested/point"}
                    }}]}]}
        },
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"instance","name":"Instance"},
                {"id":"unset","name":"Unset","components":[{"type":"zeph/luau-script","version":1,
                    "fields":{"source":"script/target-check"}}]},
                {"id":"disabled","name":"Disabled","components":[{"type":"zeph/luau-script","version":1,
                    "fields":{"source":"script/target-check","enabled":false}}]}
            ],"prefab_instances":[{"anchor":"instance","prefab":"assembly"}]
        }}]}"#;
    let project = Project::read_manifest(manifest.as_slice())?;
    let scene = project.scenes[0]
        .entities()
        .context("missing entity scene")?;
    let member_id = |path| {
        scene
            .entities
            .iter()
            .find(|entity| {
                scene
                    .prefab_member(&entity.id)
                    .is_some_and(|member| member.anchor == "instance" && member.source == path)
            })
            .map(|entity| entity.id.as_str())
            .with_context(|| format!("missing prefab member {path}"))
    };
    let scripted = member_id("scripted")?;
    let target = member_id("nested/point")?;

    let root = tempfile::tempdir()?;
    fs::write(root.path().join("project.json"), manifest)?;
    let source = root.path().join("assets/script/target-check.luau");
    fs::create_dir_all(source.parent().unwrap())?;
    fs::write(
        source,
        format!(
            r#"--@property {{"name":"target","type":"entity","default":null}}
return function(_, _, _, properties)
    if properties.target == nil then return {{{{1, 1, 0, 0}}}} end
    assert(properties.target == "{target}")
    return {{{{1, 2, 0, 0}}}}
end"#
        ),
    )?;
    let loaded = Project::load(root.path())?;
    let mut play = SceneRenderer::new(&loaded, 0)?;
    play.advance_simulation(Duration::from_millis(17))?;
    assert!(play.entity_script_faults().next().is_none());
    assert_eq!(translation(&play, scripted), [2.0, 0.0, 0.0]);
    assert_eq!(translation(&play, "unset"), [1.0, 0.0, 0.0]);
    assert_eq!(translation(&play, "disabled"), [0.0; 3]);
    Ok(())
}

#[test]
fn luau_asset_property_passes_the_qualified_id_or_nil_to_play() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("assets/script/texture-check.luau");
    let texture = root.path().join("assets/texture/checker.zasset");
    fs::create_dir_all(source.parent().unwrap())?;
    fs::create_dir_all(texture.parent().unwrap())?;
    fs::write(
        texture,
        include_bytes!("../../../../projects/showcase/assets/texture/checker.zasset"),
    )?;
    fs::write(
        source,
        r#"--@property {"name":"icon","type":"asset","asset_kind":"texture","default":null}
return function(_, actors, _, properties)
    if properties.icon == nil then return {{actors[1].id, 1, 0, 0}} end
    assert(properties.icon == "texture/checker")
    return {{actors[1].id, 2, 0, 0}}
end"#,
    )?;
    fs::write(
        root.path().join("project.json"),
        br#"{
        "version":1,"title":"Script property test","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"configured","name":"Configured","components":[{
                    "type":"zeph/luau-script","version":1,"fields":{
                        "source":"script/texture-check",
                        "script_property/script/texture-check/icon":{"type":"asset","value":"texture/checker"}
                    }}]},
                {"id":"unset","name":"Unset","components":[{"type":"zeph/luau-script","version":1,
                    "fields":{"source":"script/texture-check"}}]}
            ]
        }}]}"#,
    )?;
    let project = Project::load(root.path())?;
    let mut play = SceneRenderer::new(&project, 0)?;
    play.advance_simulation(Duration::from_millis(17))?;
    assert!(play.entity_script_faults().next().is_none());
    assert_eq!(translation(&play, "configured"), [2.0, 0.0, 0.0]);
    assert_eq!(translation(&play, "unset"), [1.0, 0.0, 0.0]);
    Ok(())
}

#[test]
fn luau_script_properties_survive_prefab_overrides_undo_and_export() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let source = root.path().join("assets/script/configured.luau");
    fs::create_dir_all(source.parent().unwrap())?;
    let write_source = |rate| {
        fs::write(
            &source,
            format!(
                r#"--@property {{"name":"rate","default":{rate},"min":1,"max":5}}
--@property {{"name":"reverse","default":false}}
--@property {{"name":"count","type":"integer_slider","default":0,"min":0,"max":5}}
--@property {{"name":"message","type":"string","default":""}}
--@property {{"name":"offset","type":"vector3","default":[0,0,0]}}
return function(tick, actors, speed, settings)
    local rate = if settings.reverse then -settings.rate else settings.rate
    local bonus = if settings.message == "yes" then settings.count else 0
    return {{{{1, rate + bonus + settings.offset.x, settings.offset.y, speed + settings.offset.z}}}}
end"#
            ),
        )
    };
    write_source(1)?;
    let component =
        json!({"type":LUAU_SCRIPT_ID,"version":1,"fields":{"source":"script/configured"}});
    let document = json!({
        "version":1,"title":"Script properties","default_scene":"lab",
        "prefabs":{"unit":{"version":1,"entities":[{"id":"part","name":"Part",
            "visual":{"type":"cube"},"components":[component.clone()]}]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"plain","name":"Plain","visual":{"type":"cube"},"components":[component]},
                {"id":"linked","name":"Linked"}],
            "editor_states":{"plain":{"locked":true,"hidden":false}},
            "prefab_instances":[{"anchor":"linked","prefab":"unit"}]
        }}]
    });
    fs::write(&manifest, serde_json::to_vec(&document)?)?;
    let mut session = EditSession::load(root.path())?;
    let scene = session.inspect_scene("lab")?.scene.entities().unwrap();
    let linked = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .context("linked Luau entity")?
        .id
        .clone();
    let asset = AssetId::parse("script/configured")?;
    let edit = |name, value| EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec![linked.clone()],
        property: EntityPropertyEdit::Component {
            component: LUAU_SCRIPT_ID.into(),
            property: override_key(&asset, name),
            value,
        },
    };
    let positions = |project: &Project| -> Result<([f32; 3], [f32; 3])> {
        let mut renderer = SceneRenderer::new(project, 0)?;
        renderer.advance_simulation(Duration::from_millis(17))?;
        assert!(renderer.entity_script_faults().next().is_none());
        Ok((
            translation(&renderer, "plain"),
            translation(&renderer, &linked),
        ))
    };
    assert_eq!(
        positions(session.project())?,
        ([1.0, 0.0, 1.0], [1.0, 0.0, 1.0])
    );
    use crate::script_properties::ScriptValue;
    for (name, value) in [
        ("count", ScriptValue::Integer(3)),
        ("message", ScriptValue::String("yes".into())),
        ("offset", ScriptValue::Vector3([2.0, 4.0, 6.0])),
    ] {
        session.execute(edit(name, Some(ComponentValue::Script(value))))?;
    }
    assert_eq!(positions(session.project())?.1, [6.0, 4.0, 7.0]);
    for _ in 0..3 {
        session.execute(EditCommand::Undo {})?;
    }
    session.execute(edit("rate", Some(ComponentValue::Number(3.0))))?;
    session.execute(edit("reverse", Some(ComponentValue::Bool(true))))?;
    assert_eq!(positions(session.project())?.1, [-3.0, 0.0, 1.0]);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(positions(session.project())?.1, [3.0, 0.0, 1.0]);
    session.execute(EditCommand::Redo {})?;

    let saved = session.manifest_json()?;
    let json: Value = serde_json::from_slice(&saved)?;
    let overrides = &json["scenes"][0]["geometry"]["prefab_instances"][0]["overrides"];
    assert_eq!(
        overrides["part"]["components"][LUAU_SCRIPT_ID]["fields"][override_key(&asset, "rate")],
        json!(3.0)
    );
    fs::write(&manifest, saved)?;
    write_source(2)?;
    let mut reopened = EditSession::load(root.path())?;
    assert_eq!(
        positions(reopened.project())?,
        ([2.0, 0.0, 1.0], [-3.0, 0.0, 1.0])
    );
    reopened.execute(edit("rate", None))?;
    assert_eq!(positions(reopened.project())?.1, [-2.0, 0.0, 1.0]);
    reopened.execute(EditCommand::Undo {})?;

    fs::write(&manifest, reopened.manifest_json()?)?;
    let mut source_project = Project::load(root.path())?;
    let exported = source_project
        .export_manifest()?
        .context("exported manifest")?;
    fs::write(&manifest, exported)?;
    let packaged = Project::load(root.path())?;
    assert!(
        !packaged.scenes[0]
            .entities()
            .unwrap()
            .editor_state("plain")
            .locked
    );
    assert_eq!(positions(&packaged)?, ([2.0, 0.0, 1.0], [-3.0, 0.0, 1.0]));
    Ok(())
}
