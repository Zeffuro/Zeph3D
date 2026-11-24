use super::*;

#[test]
fn recipe_control_stages_cancels_and_applies_one_undoable_change() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let inspect = || json!({"kind":"inspect"});
    let preview = || {
        json!({"kind":"preview_recipe","request":{
            "scene":"prefab-workshop","recipe":"signal-display","instance":"test-recipe",
            "mode":"linked","parameters":{"beacon_name":"Test","beacon_height":0.45}
        }})
    };
    let planned = || json!({"kind":"inspect_recipe_preview"});
    let responses = request_all(
        &path,
        &[
            json!({"kind":"select_scene","scene":"prefab-workshop"}),
            inspect(),
            json!({"kind":"inspect_recipes","recipe":"signal-display"}),
            preview(),
            planned(),
            inspect(),
            json!({"kind":"cancel_recipe_preview"}),
            planned(),
            preview(),
            json!({"kind":"apply_recipe_preview"}),
            inspect(),
            json!({"kind":"invoke","action":"undo"}),
            inspect(),
            json!({"kind":"invoke","action":"redo"}),
            inspect(),
            json!({"kind":"preview_recipe_refresh","request":{
                "scene":"prefab-workshop","instance":"test-recipe","parameters":{"beacon_name":"Refreshed"}
            }}),
            json!({"kind":"invoke","action":"set_scene_title","edit":{
                "command":"set_scene_title","scene":"prefab-workshop","title":"Updated workshop"
            }}),
            planned(),
            json!({"kind":"apply_recipe_preview"}),
            json!({"kind":"select_entity","entity":"test-recipe"}),
            json!({"kind":"preview_recipe_refresh","request":{
                "scene":"prefab-workshop","instance":"test-recipe"
            }}),
            json!({"kind":"transform_selection","operation":{"kind":"translate","delta":[0.25,0.0,0.0]}}),
            planned(),
        ],
    )?;
    for row in &responses[..18] {
        assert!(row.get("error").is_none(), "{row}");
    }
    let result = |i: usize| &responses[i]["result"];
    assert_eq!(result(2)["recipe"]["dependencies"]["usable"], true);
    assert_eq!(result(3)["mode"], "linked");
    assert_eq!(result(4)["preview"], *result(3));
    assert_eq!(result(4)["visible"], true);
    assert_eq!(result(1)["scene"], result(5)["scene"]);
    assert_eq!(result(1)["revision"], result(5)["revision"]);
    assert_eq!(result(5)["dirty"], false);
    assert_eq!(result(6)["cleared"], true);
    assert!(result(7).is_null());
    assert_eq!(result(8), result(3));
    assert_eq!(result(10)["active_entity"], "test-recipe");
    assert_eq!(result(10)["dirty"], true);
    assert_eq!(result(12)["scene"], result(1)["scene"]);
    assert_eq!(result(14)["scene"], result(10)["scene"]);
    assert_eq!(result(15)["parameters"]["beacon_name"], "Refreshed");
    assert!(result(17).is_null());
    assert!(
        responses[18]["error"]
            .as_str()
            .expect("error")
            .contains("Preview a recipe first")
    );
    assert!(responses[19].get("error").is_none(), "{}", responses[19]);
    assert!(responses[20].get("error").is_none(), "{}", responses[20]);
    assert_eq!(result(21)["changed"], true, "{}", responses[21]);
    assert!(result(22).is_null());
    Ok(())
}
