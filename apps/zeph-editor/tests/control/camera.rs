use super::*;

#[test]
fn construction_grid_is_saved_as_an_editor_preference() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let original = fs::read(&manifest)?;
    let replies = request_all(
        &manifest,
        &[
            json!({"kind":"inspect"}),
            json!({"kind":"navigate","command":{"operation":"axis_view","view":"front"}}),
            json!({"kind":"inspect"}),
            json!({"kind":"navigate","command":{"operation":"axis_view","view":"right"}}),
            json!({"kind":"inspect"}),
            json!({"kind":"navigate","command":{"operation":"axis_view","view":"top"}}),
            json!({"kind":"inspect"}),
            json!({"kind":"set_motion_vectors","enabled":true}),
            json!({"kind":"inspect"}),
            json!({"kind":"set_motion_vectors","enabled":false}),
            json!({"kind":"set_ascii_view","enabled":true}),
            json!({"kind":"inspect"}),
            json!({"kind":"set_ascii_view","enabled":false}),
            json!({"kind":"play","command":{"operation":"start"}}),
            json!({"kind":"inspect"}),
            json!({"kind":"play","command":{"operation":"stop"}}),
            json!({"kind":"inspect"}),
            json!({"kind":"set_construction_grid","enabled":false}),
            json!({"kind":"inspect"}),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(replies[0]["result"]["viewport"]["construction_grid"], true);
    for (index, name) in [(2, "xy"), (4, "yz"), (6, "xz"), (16, "xz")] {
        let state = &replies[index]["result"];
        assert_eq!(state["viewport"]["grid_plane"], name);
        assert_eq!(state["revision"], 0);
        assert_eq!(state["dirty"], false);
    }
    for index in [8, 11, 14] {
        let viewport = &replies[index]["result"]["viewport"];
        assert_eq!(viewport["construction_grid"], true);
        assert!(viewport["grid_plane"].is_null());
    }
    let disabled = &replies[18]["result"];
    assert_eq!(disabled["viewport"]["construction_grid"], false);
    assert!(disabled["viewport"]["grid_plane"].is_null());
    assert_eq!(disabled["revision"], 0);
    assert_eq!(disabled["dirty"], false);

    let reopened = request_all(
        &manifest,
        &[
            json!({"kind":"inspect_preferences"}),
            json!({"kind":"reset_preferences"}),
            json!({"kind":"inspect_preferences"}),
        ],
    )?;
    for reply in &reopened {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(reopened[0]["result"]["construction_grid"], false);
    assert_eq!(reopened[2]["result"]["construction_grid"], true);
    assert_eq!(fs::read(&manifest)?, original);
    Ok(())
}

#[test]
fn orthographic_axis_views_are_pickable_and_leave_the_document_clean() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let original = fs::read(&manifest)?;
    let views = ["front", "back", "left", "right", "top", "bottom"];
    let mut requests = Vec::new();
    for view in views {
        requests.extend([
            json!({"kind":"navigate","command":{"operation":"axis_view","view":view}}),
            json!({"kind":"pick","cursor":[480.0,300.0]}),
            json!({"kind":"inspect"}),
        ]);
    }
    requests.extend([
        json!({"kind":"navigate","command":{"operation":"reset"}}),
        json!({"kind":"inspect"}),
    ]);

    let replies = request_all(&manifest, &requests)?;
    for (view, group) in views.into_iter().zip(replies.as_chunks::<3>().0) {
        assert!(group[0].get("error").is_none(), "{group:?}");
        assert_eq!(group[1]["result"]["hit"], "child", "{view}");
        let state = &group[2]["result"];
        assert_eq!(state["viewport"]["camera"]["axis_view"], view);
        assert_eq!(state["viewport"]["camera"]["projection"], "orthographic");
        assert_eq!(state["revision"], 0);
        assert_eq!(state["dirty"], false);
    }
    let reset = &replies.last().context("missing reset result")?["result"]["viewport"]["camera"];
    assert!(reset["axis_view"].is_null());
    assert_eq!(reset["projection"], "perspective");
    assert_eq!(fs::read(&manifest)?, original);
    Ok(())
}
