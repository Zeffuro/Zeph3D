use std::fs;

use super::{
    Context, PATROL_ID, Project, Result, SAMPLE, SceneRenderer, Value, inspect, json, register,
};

#[derive(Clone, Copy)]
enum Rejection {
    ReadOnly,
    WorldTransform,
}

#[test]
#[cfg(feature = "luau")]
fn luau_script_controls_registered_patrol_and_rejects_partial_updates() -> Result<()> {
    use zeph_render::components::LUAU_SCRIPT_ID;

    for rejection in [Rejection::ReadOnly, Rejection::WorldTransform] {
        let (command, fault) = match rejection {
            Rejection::ReadOnly => ("patrol.distance = 100", "read-only"),
            Rejection::WorldTransform => (
                "entities.marker.transform.scale = {x = 50000, y = 1, z = 1}",
                "world transform",
            ),
        };
        let script = include_str!("patrol_scripts/switch.luau").replace("-- REJECT", command);
        for controller_first in [true, false] {
            run(
                LUAU_SCRIPT_ID,
                "script",
                "luau",
                script.as_bytes(),
                controller_first,
                fault,
            )?;
        }
    }
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn wasm_script_controls_registered_patrol_and_rejects_partial_updates() -> Result<()> {
    use zeph_render::{components::WASM_SCRIPT_ID, pack_rust_script_properties};

    for rejection in [Rejection::ReadOnly, Rejection::WorldTransform] {
        let (command, fault) = match rejection {
            Rejection::ReadOnly => (
                "(if (i32.eqz (call $set_number (local.get $distance) (f32.const 100))) (then unreachable))",
                "unreachable",
            ),
            Rejection::WorldTransform => (
                "(call $assert (call $write (local.get $marker) (i32.const 3) (i32.const 3)
                    (i32.reinterpret_f32 (f32.const 50000)) (i32.reinterpret_f32 (f32.const 1))
                    (i32.reinterpret_f32 (f32.const 1))))",
                "world transform",
            ),
        };
        let guest = include_str!("patrol_scripts/switch.wat").replace(";; REJECT", command);
        let wasm = wat::parse_str(guest)?;
        let script = pack_rust_script_properties(
            r#"
//@property {"name":"target","type":"entity","default":null}
//@property {"name":"alias","type":"entity","default":null}
//@property {"name":"marker","type":"entity","default":null}
//@property {"name":"unset","type":"entity","default":null}
"#,
            &wasm,
        )?;
        for controller_first in [true, false] {
            run(
                WASM_SCRIPT_ID,
                "plugin",
                "wasm",
                &script,
                controller_first,
                fault,
            )?;
        }
    }
    Ok(())
}

fn run(
    component: &str,
    namespace: &str,
    extension: &str,
    script: &[u8],
    controller_first: bool,
    fault: &str,
) -> Result<()> {
    register()?;
    let root = tempfile::tempdir()?;
    let asset_dir = root.path().join("assets").join(namespace);
    fs::create_dir_all(&asset_dir)?;
    fs::write(asset_dir.join(format!("patrol-switch.{extension}")), script)?;
    let asset = format!("{namespace}/patrol-switch");
    let mut fields = json!({"source": asset});
    for (name, id) in [
        ("target", "legacy"),
        ("alias", "legacy"),
        ("marker", "marker"),
    ] {
        fields[format!("script_property/{asset}/{name}")] =
            json!({ "type": "entity", "value": id });
    }
    let controller = json!({
        "id": "controller", "name": "Patrol switch",
        "components": [{ "type": component, "version": 1, "required": true, "fields": fields }]
    });
    let mut document: Value = serde_json::from_slice(SAMPLE)?;
    let entities = document["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .context("missing Patrol fixture entities")?;
    let index = if controller_first { 0 } else { entities.len() };
    entities.insert(index, controller);
    entities.extend([
        json!({ "id": "stage", "name": "Stage", "transform": { "scale": [128, 1, 1] } }),
        json!({ "id": "marker", "name": "Marker", "parent": "stage" }),
    ]);
    fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&document)?,
    )?;
    let project = Project::load(root.path())?;
    let mut renderer = SceneRenderer::new(&project, 0)?;
    let patrol = |renderer: &SceneRenderer| inspect(renderer, "legacy");
    let scene = project.scenes[0]
        .entities()
        .context("missing Patrol scene")?;
    let other = scene
        .entities
        .iter()
        .find(|entity| entity.id != "legacy" && entity.components.get(PATROL_ID).is_some())
        .context("missing untargeted patrol")?;
    assert_eq!(patrol(&renderer)?["distance"], json!(0.0));
    assert_eq!(patrol(&renderer)?["speed"], json!(1.0));
    assert_eq!(patrol(&renderer)?["enabled"], json!(true));
    let mut before_pause = 0.0;
    for tick in 1..=9 {
        renderer.advance_simulation(std::time::Duration::from_millis(tick * 17))?;
        let state = patrol(&renderer)?;
        let distance = state["distance"].as_f64().context("invalid distance")?;
        assert_eq!(state["speed"], json!(if tick < 3 { 1.0 } else { 3.0 }));
        assert_eq!(state["enabled"], json!(!(3..=5).contains(&tick)));
        assert_eq!(state["range"], json!(2.0));
        assert_eq!(inspect(&renderer, &other.id)?["enabled"], json!(true));
        match tick {
            1 | 2 => assert_distance(distance, tick as f64 / 60.0),
            3 => {
                before_pause = if controller_first { 2.0 } else { 3.0 } / 60.0;
                assert_distance(distance, before_pause);
            }
            4 | 5 => assert_distance(distance, before_pause),
            6 if !controller_first => assert_distance(distance, before_pause),
            _ => assert_distance(distance, tick as f64 * 3.0 / 60.0),
        }
        let observed_fault = controller_fault(&renderer);
        if tick < 8 {
            assert_eq!(observed_fault, None);
        } else {
            let observed_fault = observed_fault.context("expected rejected script callback")?;
            assert!(observed_fault.contains(fault), "{observed_fault}");
        }
    }
    let reset = SceneRenderer::new(&project, 0)?;
    assert_eq!(patrol(&reset)?["distance"], json!(0.0));
    assert_eq!(patrol(&reset)?["speed"], json!(1.0));
    assert_eq!(controller_fault(&reset), None);
    Ok(())
}

fn controller_fault(renderer: &SceneRenderer) -> Option<&str> {
    renderer.entity_script_fault("controller").or_else(|| {
        renderer
            .entity_wasm_faults()
            .find_map(|(id, fault)| (id == "controller").then_some(fault))
    })
}

fn assert_distance(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "distance {actual}, expected {expected}"
    );
}
