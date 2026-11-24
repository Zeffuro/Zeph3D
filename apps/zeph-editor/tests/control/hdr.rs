use super::*;

#[test]
fn entity_hdr_control_reports_authored_settings_and_transaction_preview() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let inspect = json!({"kind":"inspect"});
    let settings = json!({"exposure_ev":1.5,"sun_intensity":4.0,"environment":"courtyard"});
    let enable = json!({"command":"set_entity_hdr","scene":"workshop","hdr":settings});
    let disable = json!({"command":"set_entity_hdr","scene":"workshop","hdr":null});
    let preview_disable = json!({"kind":"preview_edit","edits":[disable]});
    let requests = [
        inspect.clone(),
        json!({"kind":"invoke","action":"set_entity_hdr","edit":enable}),
        json!({"kind":"set_fog_preview","enabled":true}),
        inspect.clone(),
        json!({"kind":"begin_edit"}),
        preview_disable.clone(),
        inspect.clone(),
        json!({"kind":"cancel_edit"}),
        inspect.clone(),
        json!({"kind":"begin_edit"}),
        preview_disable,
        json!({"kind":"commit_edit"}),
        json!({"kind":"invoke","action":"undo"}),
        inspect.clone(),
        json!({"kind":"invoke","action":"save"}),
    ];
    let replies = request_all(root.path(), &requests)?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }

    let original = &replies[0]["result"];
    assert_eq!(original["supports_entity_hdr"], true);
    assert_eq!(original["supports_scene_hdr"], true);
    assert!(original["hdr"].is_null());
    let authored = &replies[3]["result"];
    for field in ["exposure_ev", "sun_intensity", "environment"] {
        assert_eq!(authored["hdr"][field], settings[field]);
    }
    assert_eq!(authored["viewport"]["lighting_preview"], "fog");

    let provisional = &replies[6]["result"];
    assert!(provisional["hdr"].is_null());
    assert!(provisional["viewport"]["lighting_preview"].is_null());
    let canceled = &replies[8]["result"];
    assert_eq!(canceled["hdr"], authored["hdr"]);
    assert_eq!(canceled["viewport"]["lighting_preview"], "fog");
    assert_eq!(replies[11]["result"]["changed"], true);

    let restored = &replies[13]["result"];
    assert_eq!(restored["hdr"], authored["hdr"]);
    assert!(restored["viewport"]["lighting_preview"].is_null());
    let reopened = request_all(root.path(), &[inspect])?;
    assert_eq!(reopened[0]["result"]["hdr"], authored["hdr"]);
    assert_eq!(reopened[0]["result"]["dirty"], false);
    Ok(())
}

#[test]
fn skinned_hdr_control_keeps_effects_and_animation_independently_editable() -> Result<()> {
    let root = tempfile::tempdir()?;
    super::animation::write_animation_fixture(root.path())?;
    let invoke = |action| json!({"kind":"invoke","action":action});
    let edit = |action, fields: Value| {
        let mut fields = fields;
        fields["command"] = json!(action);
        json!({"kind":"invoke","action":action,"edit":fields})
    };
    let inspect = json!({"kind":"inspect"});
    let actions = json!({"kind":"actions"});
    let playback = json!({"clip":1,"blend_to":0,"blend_weight":0.25,"speed":1.25,"looping":false});
    let fog = json!({"enabled":true,"color":[0.25,0.5,0.75],"near":2.0,"far":8.0,"strength":0.5});
    let replies = request_all(
        root.path(),
        &[
            edit(
                "create_skinned_scene",
                json!({
                    "id":"animated","title":"Animated","asset":"anim/signal-arm"
                }),
            ),
            inspect.clone(),
            actions.clone(),
            edit(
                "set_entity_hdr",
                json!({
                    "scene":"animated","hdr":{"exposure_ev":1.25,"environment":"courtyard","sun_intensity":3.0}
                }),
            ),
            actions,
            edit("set_fog", json!({"scene":"animated","fog":fog})),
            edit(
                "set_animation_playback",
                json!({"scene":"animated","playback":playback}),
            ),
            inspect.clone(),
            invoke("undo"),
            inspect.clone(),
            invoke("redo"),
            json!({"kind":"set_fog_preview","enabled":true}),
            edit("set_entity_hdr", json!({"scene":"animated","hdr":null})),
            inspect.clone(),
            invoke("undo"),
            inspect.clone(),
            invoke("save"),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }

    let view = |i: usize| &replies[i]["result"];
    let unavailable = |i, id| {
        &view(i)
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == id)
            .unwrap()["unavailable"]
    };
    assert_eq!(view(1)["supports_entity_hdr"], false);
    assert_eq!(view(1)["supports_scene_hdr"], true);
    assert!(view(1)["hdr"].is_null());
    assert!(unavailable(2, "set_entity_hdr").is_null());
    assert!(unavailable(2, "set_fog").is_string());
    assert!(unavailable(4, "set_fog").is_null());
    assert!(unavailable(4, "set_animation_playback").is_null());

    let authored = view(7);
    assert_eq!(authored["hdr"]["fog"], fog);
    assert_eq!(authored["hdr"]["environment"], "courtyard");
    assert_eq!(authored["animation"]["playback"], playback);
    assert_eq!(view(9)["animation"], view(1)["animation"]);
    assert_eq!(view(9)["hdr"], authored["hdr"]);
    assert!(view(13)["hdr"].is_null());
    assert_eq!(view(13)["animation"], authored["animation"]);
    assert!(view(13)["viewport"]["lighting_preview"].is_null());
    assert_eq!(view(15)["hdr"], authored["hdr"]);
    assert!(view(15)["viewport"]["lighting_preview"].is_null());

    let reopened = request_all(
        root.path(),
        &[json!({"kind":"select_scene","scene":"animated"}), inspect],
    )?;
    assert_eq!(reopened[1]["result"]["hdr"], authored["hdr"]);
    assert_eq!(reopened[1]["result"]["animation"], authored["animation"]);
    Ok(())
}
