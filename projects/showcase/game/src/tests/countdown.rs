use crate::countdown::COUNTDOWN_ID;

use super::*;

#[test]
fn countdown_migrates_with_patrol_and_keeps_linked_instances_independent() -> Result<()> {
    register()?;
    let mut sample: Value = serde_json::from_slice(SAMPLE)?;
    let scene = &mut sample["scenes"][0]["geometry"];
    scene["entities"][0]["components"]
        .as_array_mut()
        .context("missing legacy components")?
        .push(json!({
            "type": COUNTDOWN_ID, "version": 1, "fields": {"duration_ms": 250}
        }));
    scene["prefab_instances"][0]["overrides"]["mover"]["components"][COUNTDOWN_ID] = json!({
        "type": COUNTDOWN_ID, "version": 1, "fields": {"duration_ms": 750}
    });
    sample["prefabs"]["patrol-cube"]["entities"][0]["components"]
        .as_array_mut()
        .context("missing patrol prefab components")?
        .push(json!({"type": COUNTDOWN_ID, "version": 1}));
    let original = EditSession::read_manifest(serde_json::to_vec(&sample)?.as_slice())?;
    let geometry = original.project().scenes[0]
        .entities()
        .context("missing scene")?;
    let mover = |anchor| -> Result<String> {
        geometry
            .entities
            .iter()
            .find(|entity| {
                geometry
                    .prefab_member(&entity.id)
                    .is_some_and(|member| member.anchor == anchor)
            })
            .map(|entity| entity.id.clone())
            .context("missing prefab member")
    };
    let standard = mover("standard")?;
    let slow = mover("slow")?;

    let migration = original.preview_component_migration()?;
    assert_eq!(migration.steps().len(), 2);
    let step = migration
        .steps()
        .iter()
        .find(|step| step.component == COUNTDOWN_ID)
        .context("missing Countdown migration")?;
    assert_eq!((step.from_version, step.to_version), (1, 2));
    assert_eq!(
        (
            step.scene_entities,
            step.prefab_entities,
            step.instance_overrides
        ),
        (1, 1, 1)
    );
    let bytes = migration.manifest().context("missing migrated manifest")?;
    let manifest: Value = serde_json::from_slice(bytes)?;
    let prefab_mover = &manifest["prefabs"]["patrol-cube"]["entities"][0];
    let timer = prefab_mover["components"]
        .as_array()
        .context("missing migrated prefab components")?
        .iter()
        .find(|record| record["type"] == COUNTDOWN_ID)
        .context("missing migrated prefab countdown")?;
    assert_eq!(timer["fields"], json!({"duration": 3.0, "enabled": true}));
    assert_eq!(
        manifest["scenes"][0]["geometry"]["prefab_instances"][0]["overrides"]["mover"]["components"]
            [COUNTDOWN_ID]["fields"],
        json!({"duration": 0.75, "enabled": true})
    );
    let mut edited = EditSession::read_manifest(bytes)?;
    let mut live = SceneRenderer::new(original.project(), 0)?;
    let mut migrated = SceneRenderer::new(edited.project(), 0)?;
    let field = |renderer: &SceneRenderer, id: &str| -> Result<Value> {
        let countdown = renderer
            .runtime_components(id)
            .context("missing live entity")?
            .into_iter()
            .find(|component| component.id == COUNTDOWN_ID)
            .context("missing live Countdown")?;
        Ok(Value::Object(countdown.fields))
    };
    for (id, duration) in [
        ("legacy", 0.25),
        (slow.as_str(), 0.75),
        (standard.as_str(), 3.0),
    ] {
        assert_eq!(
            field(&live, id)?,
            json!({"duration": duration, "enabled": true, "remaining": duration, "complete": false})
        );
    }
    for frame in 1..=15 {
        for renderer in [&mut live, &mut migrated] {
            renderer.advance_simulation(Duration::from_millis(frame * 50))?;
        }
        for id in ["legacy", &slow, &standard] {
            assert_eq!(field(&live, id)?, field(&migrated, id)?);
            assert_eq!(inspect(&live, id)?, inspect(&migrated, id)?);
        }
    }
    assert_eq!(field(&live, "legacy")?["remaining"], json!(0.0));
    assert_eq!(field(&live, &slow)?["complete"], json!(true));
    assert_eq!(field(&live, &standard)?["remaining"], json!(2.25));
    assert_eq!(inspect(&live, "legacy")?["distance"], json!(0.75));

    let command = |field, value| EditCommand::SetEntityProperty {
        scene: "patrol".into(),
        entities: vec![standard.clone()],
        property: EntityPropertyEdit::ComponentFields {
            component: COUNTDOWN_ID.into(),
            fields: [(String::from(field), Some(value))].into(),
        },
    };
    let baseline = edited.manifest_json()?;
    assert!(
        edited
            .execute(command("complete", ComponentValue::Bool(true)))
            .is_err()
    );
    assert_eq!(edited.manifest_json()?, baseline);
    assert!(!edited.can_undo());
    edited.execute(command("enabled", ComponentValue::Bool(false)))?;
    let saved = edited.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    let mut live = SceneRenderer::new(reopened.project(), 0)?;
    live.advance_simulation(Duration::from_millis(50))?;
    assert_eq!(field(&live, &standard)?["remaining"], json!(3.0));
    assert_eq!(field(&live, &standard)?["enabled"], json!(false));
    assert_eq!(field(&live, &slow)?["enabled"], json!(true));
    let saved_manifest: Value = serde_json::from_slice(&saved)?;
    let baseline_manifest: Value = serde_json::from_slice(&baseline)?;
    assert_eq!(saved_manifest["prefabs"], baseline_manifest["prefabs"]);
    edited.execute(EditCommand::Undo {})?;
    assert_eq!(edited.manifest_json()?, baseline);
    edited.execute(EditCommand::Redo {})?;
    assert_eq!(edited.manifest_json()?, saved);
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn spawned_countdown_ticks_from_its_own_start_and_resumes_after_pause() -> Result<()> {
    let project = tempfile::tempdir()?;
    let scripts = project.path().join("assets/script");
    std::fs::create_dir_all(&scripts)?;
    std::fs::write(
        scripts.join("dispatch.luau"),
        r#"
--@property {"name":"recipe","type":"prefab","default":null}
local first, second, frozen

local function timer(root)
    return assert(assert(root:child(1)):component("showcase/countdown"))
end

return function(tick)
    if tick == 1 then
        first = assert(world.spawn(script.recipe, {x=-2,y=0,z=0}))
    elseif tick == 3 then
        second = assert(world.spawn(script.recipe, {x=2,y=0,z=0}))
        local left = timer(first)
        frozen = left.remaining
        assert(frozen < left.duration and frozen > 0 and not left.complete)
        left.enabled = false
    elseif tick == 4 then
        local child = assert(second:child(1))
        local right = timer(second)
        assert(child:component("showcase/patrol"))
        assert(right.remaining == right.duration and right.remaining > frozen)
        right.duration = 0
    elseif tick == 5 then
        local left = timer(first)
        assert(not left.enabled and left.remaining == frozen and not left.complete)
        assert(timer(second).complete and timer(second).remaining == 0)
        left.enabled = true
    elseif tick == 7 then
        assert(timer(first).enabled and timer(first).remaining < frozen)
        return {{1,7,0,0}}
    elseif tick == 8 then
        timer(first).complete = true
    end
    return {}
end"#,
    )?;
    register()?;
    let manifest = json!({
        "version":1,"title":"Countdown","default_scene":"lab",
        "prefabs":{"timed":{"version":1,"entities":[
            {"id":"timer","name":"Timer","components":[
                {"type": COUNTDOWN_ID,"version":2},
                {"type": PATROL_ID,"version":2}
            ]}
        ]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"dispatch","name":"Dispatch","components":[{
               "type":"zeph/luau-script","version":1,"fields":{"source":"script/dispatch",
               "script_property/script/dispatch/recipe":{"type":"prefab","value":"timed"}}}]}]
        }}]
    });
    std::fs::write(project.path().join("project.json"), manifest.to_string())?;
    let loaded = Project::load(project.path())?;
    let mut renderer = SceneRenderer::new(&loaded, 0)?;
    for tick in 1..=7 {
        renderer.advance_simulation(Duration::from_millis(tick * 17))?;
        let faults: Vec<_> = renderer.entity_script_faults().collect();
        assert!(faults.is_empty(), "tick {tick}: {faults:?}");
    }
    assert_eq!(
        renderer
            .authored_translations()
            .find(|(id, _)| *id == "dispatch"),
        Some(("dispatch", [7., 0., 0.]))
    );
    renderer.advance_simulation(Duration::from_millis(8 * 17))?;
    let fault = renderer
        .entity_script_faults()
        .next()
        .context("writing to completion should fault")?;
    assert!(format!("{fault:?}").contains("read-only"), "{fault:?}");
    Ok(())
}
