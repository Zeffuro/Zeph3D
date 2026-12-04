use std::{fs, time::Duration};

use zeph_render::action_replay::{Recorder, Recording};

use super::{Project, Result, SceneRenderer, json, register};

#[test]
fn spawned_patrol_fields_are_independent_and_bind_to_member_scripts() -> Result<()> {
    register()?;
    let project = tempfile::tempdir()?;
    let scripts = project.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("dispatch.luau"),
        include_str!("spawned_patrol/dispatch.luau"),
    )?;
    fs::write(
        scripts.join("watch.luau"),
        r#"
--@property {"name":"target","type":"entity","default":null}
return function(tick)
    if tick == 3 then
        local patrol = assert(entities.target:component("showcase/patrol"))
        if patrol.speed == 6 then
            patrol.enabled = false
        end
    end
    return {}
end"#,
    )?;
    let manifest = json!({
        "version":1,"title":"Patrol Dispatch","default_scene":"lab",
        "prefabs":{"patrol":{"version":1,"entities":[
            {"id":"mover","name":"Mover","visual":{"type":"cube"},
             "components":[{"type":"showcase/patrol","version":2}]},
            {"id":"watcher","name":"Watcher","components":[{
             "type":"zeph/luau-script","version":1,"fields":{"source":"script/watch",
             "script_property/script/watch/target":{"type":"entity","value":"mover"}}}]}
        ]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"dispatch","name":"Dispatch","components":[{
               "type":"zeph/luau-script","version":1,"fields":{"source":"script/dispatch",
               "script_property/script/dispatch/recipe":{"type":"prefab","value":"patrol"}}}]}]
        }}]
    });
    fs::write(project.path().join("project.json"), manifest.to_string())?;
    let loaded = Project::load(project.path())?;
    for _ in 0..2 {
        let mut renderer = SceneRenderer::new(&loaded, 0)?;
        for tick in 1..=8 {
            renderer.advance_simulation(Duration::from_millis(tick * 17))?;
            let faults: Vec<_> = renderer.entity_script_faults().collect();
            assert!(faults.is_empty(), "tick {tick}: {faults:?}");
        }
        assert_eq!(
            renderer
                .authored_translations()
                .find(|(id, _)| *id == "dispatch"),
            Some(("dispatch", [8., 0., 0.]))
        );
    }

    let mut without_member_script = manifest;
    without_member_script["prefabs"]["patrol"]["entities"]
        .as_array_mut()
        .expect("Patrol prefab members")
        .pop();
    fs::write(
        project.path().join("project.json"),
        without_member_script.to_string(),
    )?;
    let dispenser = scripts.join("dispatch.luau");
    let source = r#"
--@property {"name":"recipe","type":"prefab","default":null}
local root
return function(tick)
    if tick == 1 then
        root = assert(world.spawn(script.recipe, {x=0,y=0,z=0}))
    elseif tick == 2 then
        local target = assert(root:child(1):component("showcase/patrol"))
        target.speed = 6
    end
    return {}
end"#;
    fs::write(&dispenser, source)?;
    let loaded = Project::load(project.path())?;
    let mut renderer = SceneRenderer::new(&loaded, 0)?;
    let recording = Recorder::new(&loaded, &renderer, 0, 2, None)?
        .finish()
        .encode()?;
    Recording::parse(&recording)?.run_elapsed(&loaded, 0, &mut renderer, [640., 480.])?;
    assert_eq!(renderer.entity_script_faults().count(), 0);
    fs::write(
        &dispenser,
        source.replace("target.speed = 6", "target.speed = 4"),
    )?;
    let edited = Project::load(project.path())?;
    let mut renderer = SceneRenderer::new(&edited, 0)?;
    let error = Recording::parse(&recording)?
        .run_elapsed(&edited, 0, &mut renderer, [640., 480.])
        .unwrap_err();
    assert!(error.to_string().contains("differs from the recording"));
    Ok(())
}
