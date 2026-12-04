use super::*;

#[test]
fn make_finish_marker_uses_the_selected_cube_without_arguments() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(
        &manifest,
        br#"{"version":1,"title":"Project","default_scene":"course","scenes":[
        {"id":"course","title":"Course","background":[0,0,0],"hdr":{},"geometry":{
         "type":"entities","entities":[{"id":"player","name":"Player"},
         {"id":"marker","name":"Marker","transform":{"translation":[0,1,-4]},"visual":{"type":"cube"}}],
         "character":{"actor":"player","colliders":[]}}}]}"#,
    )?;
    let replies = request_all_with_state(
        &manifest,
        Some(&root.path().join("state")),
        &[
            json!({"kind":"select_entity","entity":"marker"}),
            json!({"kind":"invoke","action":"make_finish_marker"}),
            json!({"kind":"play","command":{"operation":"start"}}),
            json!({"kind":"inspect_play_frame"}),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(
        replies[3]["result"]["gameplay_values"]["finish_status"],
        "Walk to the finish marker"
    );
    Ok(())
}

#[test]
fn make_finish_marker_uses_the_selected_sensor_and_rearms_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(
        &manifest,
        br#"{"version":1,"title":"Project","default_scene":"course","scenes":[{
            "id":"course","title":"Course","background":[0,0,0],"projection":"orthographic",
            "geometry":{"type":"entities","entities":[
                {"id":"player","name":"Player","components":[
                    {"type":"zeph/character-body-2d","version":1},
                    {"type":"zeph/circle-collider-2d","version":1},
                    {"type":"zeph/top-down-movement","version":1}
                ]},
                {"id":"marker","name":"Marker","transform":{"translation":[2,0,0]},"components":[
                    {"type":"zeph/box-collider-2d","version":1,"fields":{"sensor":true}}
                ]}
            ]}}]}"#,
    )?;
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let frame = || json!({"kind":"inspect_play_frame"});
    let move_right = |pressed| {
        json!({"kind":"game_input","event":{
            "type":"button","device":{"kind":"keyboard","id":24},
            "control":{"keyboard":"d"},"pressed":pressed
        }})
    };
    let walk = || json!({"kind":"play","command":{"operation":"advance","ticks":25}});
    let replies = request_all_with_state(
        &manifest,
        Some(&root.path().join("state")),
        &[
            json!({"kind":"select_entity","entity":"marker"}),
            json!({"kind":"invoke","action":"make_finish_marker"}),
            play("start"),
            play("pause"),
            frame(),
            move_right(true),
            walk(),
            move_right(false),
            frame(),
            menu("pause"),
            json!({"kind":"runtime_ui","command":{"operation":"navigate","direction":"down"}}),
            menu("activate"),
            frame(),
            move_right(true),
            walk(),
            move_right(false),
            frame(),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    let initial = &replies[4]["result"];
    let reached = &replies[8]["result"];
    let restarted = &replies[12]["result"];
    let reached_again = &replies[16]["result"];
    assert_eq!(
        initial["gameplay_values"]["finish_status"],
        "Walk to the finish marker"
    );
    assert_eq!(
        reached["gameplay_values"]["finish_status"],
        "Finished! Pause to restart"
    );
    assert_eq!(restarted["physics_2d"], initial["physics_2d"]);
    assert_eq!(restarted["gameplay_values"], initial["gameplay_values"]);
    assert_eq!(reached_again["gameplay_values"], reached["gameplay_values"]);
    Ok(())
}

#[test]
fn game_variables_follow_ui_scene_travel_and_reset_on_new_play() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let scene = |id, score| {
        json!({
            "id":id,"title":id,"background":[0,0,0],
            "geometry":{"type":"entities","entities":[],"gameplay_values":{"score":score}}
        })
    };
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Project","default_scene":"title",
            "scenes":[scene("title",1),scene("course",3)]
        }))?,
    )?;
    let add_button = |node| {
        json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
            "command":"edit_runtime_ui","document":"ui/title",
            "operation":{"operation":"add_widget","node":node}
        }})
    };
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let activate = json!({"kind":"runtime_ui","command":{"operation":"activate"}});
    let frame = json!({"kind":"inspect_play_frame"});
    let replies = request_all_with_state(
        &manifest,
        Some(&root.path().join("state")),
        &[
            json!({"kind":"invoke","action":"set_game_variable","edit":{
                "command":"set_game_variable","name":"score","value":10
            }}),
            json!({"kind":"invoke","action":"create_runtime_ui","edit":{
                "command":"create_runtime_ui","scene":"title","document":"ui/title",
                "font":"texture/shaped-ui-font","starter":{"kind":"blank","page":"main-menu"}
            }}),
            json!({"kind":"invoke","action":"set_gameplay_ui_action","edit":{
                "command":"set_gameplay_ui_action","scene":"title","id":"gameplay/add-score",
                "binding":{"variable":"game/score","action":{"type":"add_integer","amount":2}}
            }}),
            add_button(json!({"id":2,"layer":"main-menu","text":"Start",
                "kind":{"type":"button","intent":{"host_action":{"id":"scene/start/course"}}}
            })),
            add_button(json!({"id":1,"layer":"main-menu","text":"Add score",
                "navigation":{"down":2},
                "kind":{"type":"button","intent":{"host_action":{"id":"gameplay/add-score"}}}
            })),
            json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
                "command":"edit_runtime_ui","document":"ui/title",
                "operation":{"operation":"set_layer_focus","layer":"main-menu","focus":1}
            }}),
            json!({"kind":"invoke","action":"save"}),
            play("start"),
            activate.clone(),
            frame.clone(),
            json!({"kind":"runtime_ui","command":{"operation":"navigate","direction":"down"}}),
            activate,
            frame.clone(),
            play("stop"),
            play("start"),
            frame,
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    for (index, scene, local, game) in [
        (9, "title", 1, 12),
        (12, "course", 3, 12),
        (15, "title", 1, 10),
    ] {
        let frame = &replies[index]["result"];
        assert_eq!(frame["scene"], scene);
        assert_eq!(
            frame["gameplay_values"],
            json!({"score":local,"game/score":game})
        );
    }
    let saved: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    assert_eq!(saved["game_variables"], json!({"score":10}));
    Ok(())
}

#[test]
fn runtime_ui_scene_actions_travel_and_quit_without_switching_the_editor_scene() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let geometry = json!({"type":"entities","entities":[]});
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Project","default_scene":"title",
            "scenes":[
                {"id":"title","title":"Workshop","background":[0,0,0],"geometry":geometry},
                {"id":"course","title":"Course","background":[0,0,1],"geometry":geometry}
            ]
        }))?,
    )?;
    let create = |scene, document, starter| {
        json!({"kind":"invoke","action":"create_runtime_ui","edit":{
            "command":"create_runtime_ui","scene":scene,"document":document,
            "font":"texture/shaped-ui-font","starter":starter
        }})
    };
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let activate = json!({"kind":"runtime_ui","command":{"operation":"activate"}});
    let frame = json!({"kind":"inspect_play_frame"});
    let replies = request_all_with_state(
        &manifest,
        Some(&root.path().join("state")),
        &[
            create(
                "title",
                "ui/title",
                json!({"kind":"title","start_scene":"course"}),
            ),
            create(
                "course",
                "ui/course",
                json!({"kind":"blank","page":"finish"}),
            ),
            json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
                "command":"edit_runtime_ui","document":"ui/course","operation":{
                    "operation":"add_widget","node":{"id":1,"layer":"finish","text":"Quit",
                        "kind":{"type":"button","intent":{"host_action":{"id":"scene/quit"}}}}
                }
            }}),
            play("start"),
            frame.clone(),
            activate.clone(),
            frame.clone(),
            activate.clone(),
            json!({"kind":"inspect_ui_authoring"}),
            play("start_ui_test"),
            play("pause"),
            activate,
            frame,
            play("step"),
            play("stop"),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(replies[4]["result"]["scene"], "title");
    assert_eq!(replies[5]["result"]["state"]["layer"], "finish");
    assert_eq!(replies[6]["result"]["scene"], "course");
    assert_eq!(replies[6]["result"]["tick"], 0);
    assert!(replies[7]["result"]["state"].is_null());
    assert_eq!(replies[8]["result"]["document_id"], "ui/title");
    assert_eq!(replies[12]["result"]["scene"], "course");
    Ok(())
}

#[test]
fn shared_pause_restart_resets_the_running_scene_after_scene_travel() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let font = "assets/texture/shaped-ui-font.zasset";
    fs::create_dir_all(root.path().join("assets/texture"))?;
    fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase")
            .join(font),
        root.path().join(font),
    )?;
    let geometry = json!({"type":"entities","entities":[]});
    let button = |id, layer, text, intent, navigation| {
        json!({
            "id":id,"layer":layer,"text":text,"kind":{"type":"button","intent":intent},
            "navigation":navigation
        })
    };
    let target = |id| json!({"host_action":{"id":id}});
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Shared UI","default_scene":"garden",
            "scenes":[
                {"id":"garden","title":"Garden","background":[0,0,0],"projection":"orthographic",
                 "geometry":geometry,"runtime_ui":{"document":"ui/shared","font":"texture/shaped-ui-font","shaped_font":true}},
                {"id":"ridge","title":"Ridge","background":[0,0,1],"geometry":geometry}
            ],
            "runtime_ui_overrides":{"ui/shared":{"schema_version":3,"startup_layer":"hud",
                "layers":[{"layer":"pause","focus":2}],"nodes":[
                    button(1,"hud","Pause",json!("pause"),json!({})),
                    button(2,"pause","Visit Ridge",target("scene/start/ridge"),json!({"down":3})),
                    button(3,"pause","Restart",target("scene/restart"),json!({"down":4})),
                    button(4,"pause","Back to Garden",target("scene/start/garden"),json!({}))
                ]}}
        }))?,
    )?;
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let down = json!({"kind":"runtime_ui","command":{"operation":"navigate","direction":"down"}});
    let frame = json!({"kind":"inspect_play_frame"});
    let requests = [
        (
            "link",
            json!({"kind":"invoke","action":"link_runtime_ui","edit":{
                "command":"link_runtime_ui","scene":"ridge","source_scene":"garden"
            }}),
        ),
        ("save", json!({"kind":"invoke","action":"save"})),
        ("start", play("start")),
        ("pause transport", play("pause")),
        ("pause garden", menu("pause")),
        ("travel to ridge", menu("activate")),
        (
            "advance ridge",
            json!({"kind":"play","command":{"operation":"advance","ticks":4}}),
        ),
        ("ridge before restart", frame.clone()),
        ("pause ridge", menu("pause")),
        ("select restart", down.clone()),
        ("restart ridge", menu("activate")),
        ("ridge after restart", frame.clone()),
        ("pause ridge again", menu("pause")),
        ("down once", down.clone()),
        ("down twice", down),
        ("travel to garden", menu("activate")),
        ("garden after travel", frame),
        ("stop", play("stop")),
        ("return to authored scene", json!({"kind":"inspect"})),
    ];
    let commands = requests
        .iter()
        .map(|(_, action)| action.clone())
        .collect::<Vec<_>>();
    let responses = request_all_with_state(&manifest, Some(&root.path().join("state")), &commands)?;
    for ((label, _), reply) in requests.iter().zip(&responses) {
        assert!(reply.get("error").is_none(), "{label}: {reply}");
    }
    let result = |label| {
        &responses[requests
            .iter()
            .position(|(name, _)| *name == label)
            .unwrap()]["result"]
    };
    assert_eq!(result("ridge before restart")["scene"], "ridge");
    assert_eq!(result("ridge before restart")["tick"], 4);
    assert_eq!(result("restart ridge")["state"]["layer"], "hud");
    assert_eq!(result("ridge after restart")["scene"], "ridge");
    assert_eq!(result("ridge after restart")["tick"], 0);
    assert_eq!(result("garden after travel")["scene"], "garden");
    assert_eq!(result("return to authored scene")["scene"]["id"], "garden");
    Ok(())
}

#[test]
fn named_page_authoring_previews_and_runs_the_saved_page_graph() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let state = root.path().join("editor-state");
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Project","default_scene":"world",
            "scenes":[{"id":"world","title":"World","background":[0,0,0],
                       "geometry":{"type":"entities","entities":[]}}]
        }))?,
    )?;
    let edit = |operation: Value| {
        json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
            "command":"edit_runtime_ui","document":"ui/world-ui","operation":operation
        }})
    };
    let inspect = || json!({"kind":"inspect_ui_authoring"});
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let replies = request_all_with_state(
        &manifest,
        Some(&state),
        &[
            json!({"kind":"invoke","action":"create_runtime_ui","edit":{
                "command":"create_runtime_ui","scene":"world","document":"ui/world-ui",
                "font":"texture/shaped-ui-font","starter":{"kind":"blank","page":"main-menu"}
            }}),
            edit(json!({"operation":"add_page","page":"credits"})),
            edit(json!({"operation":"add_widget","node":{
                "id":1,"layer":"main-menu","text":"Credits",
                "kind":{"type":"button","intent":{"open_page":{"page":"credits"}}}
            }})),
            edit(json!({"operation":"add_widget","node":{
                "id":2,"layer":"credits","text":"Back","kind":{"type":"button","intent":"back"}
            }})),
            json!({"kind":"set_ui_preview","settings":{
                "width":640,"height":480,"insets":[0,0,0,0],"layer":"credits"
            }}),
            inspect(),
            json!({"kind":"invoke","action":"test_runtime_ui"}),
            json!({"kind":"inspect_runtime_ui"}),
            menu("activate"),
            menu("activate"),
            json!({"kind":"play","command":{"operation":"stop"}}),
            json!({"kind":"invoke","action":"save"}),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    let preview = &replies[5]["result"]["preview"];
    assert_eq!(preview["settings"]["layer"], "credits");
    assert_eq!(preview["items"].as_array().unwrap().len(), 1);
    assert_eq!(preview["items"][0]["id"], 2);
    assert_eq!(replies[7]["result"]["state"]["layer"], "main-menu");
    assert_eq!(replies[8]["result"]["state"]["layer"], "credits");
    assert_eq!(replies[9]["result"]["state"]["layer"], "main-menu");

    let reopened = request_all_with_state(&manifest, Some(&state), &[inspect()])?;
    assert!(reopened[0].get("error").is_none(), "{}", reopened[0]);
    assert_eq!(
        reopened[0]["result"]["document"]["startup_layer"],
        "main-menu"
    );
    assert_eq!(
        reopened[0]["result"]["document"]["layers"][1]["layer"],
        "credits"
    );
    Ok(())
}

#[test]
fn runtime_ui_creation_restores_startup_preview_and_reopens_widget_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let state = root.path().join("editor-state");
    let geometry = json!({"type":"entities","entities":[]});
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Project","default_scene":"title",
            "scenes":[
                {"id":"title","title":"Workshop","background":[0,0,0],"geometry":geometry},
                {"id":"course","title":"Course","background":[0,0,0],"geometry":geometry},
            ]
        }))?,
    )?;
    let atlas = root.path().join("assets/texture/shaped-ui-font.zasset");
    assert!(!atlas.exists());

    let authoring = json!({"kind":"inspect_ui_authoring"});
    let invocation = |action| json!({"kind":"invoke","action":action});
    let requests = [
        json!({"kind":"invoke","action":"create_runtime_ui","edit":{
            "command":"create_runtime_ui","scene":"title","document":"ui/title-ui",
            "font":"texture/shaped-ui-font","starter":{"kind":"title","start_scene":"course"}
        }}),
        authoring.clone(),
        json!({"kind":"set_ui_preview","settings":{
            "width":640,"height":960,"insets":[8,12,8,12],"layer":"settings"
        }}),
        invocation("undo"),
        authoring.clone(),
        invocation("redo"),
        authoring.clone(),
        json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
            "command":"edit_runtime_ui","document":"ui/title-ui",
            "operation":{"operation":"set_text","widget":3,"text":"Edited Workshop"}
        }}),
        invocation("save"),
    ];
    let replies = request_all_with_state(&manifest, Some(&state), &requests)?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert!(atlas.is_file());
    assert_eq!(replies[1]["result"]["preview_enabled"], true);
    assert_eq!(
        replies[1]["result"]["preview"]["settings"]["layer"],
        "title"
    );
    assert!(replies[4]["result"]["document"].is_null());
    let restored = &replies[6]["result"];
    assert_eq!(restored["document_id"], "ui/title-ui");
    assert_eq!(restored["preview_enabled"], true);
    assert_eq!(
        restored["preview"]["settings"],
        json!({
            "width":640,"height":960,"insets":[8.0,12.0,8.0,12.0],"layer":"title"
        })
    );

    let reopened = request_all_with_state(&manifest, Some(&state), &[authoring])?;
    assert!(reopened[0].get("error").is_none(), "{}", reopened[0]);
    let document = &reopened[0]["result"]["document"];
    assert_eq!(document["startup_layer"], "title");
    assert!(
        document["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|node| { node["id"] == 3 && node["text"] == "Edited Workshop" })
    );
    Ok(())
}

#[test]
fn runtime_ui_reorder_updates_play_and_the_reopened_layout() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let state = root.path().join("editor-state");
    let geometry = json!({"type":"entities","entities":[]});
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Project","default_scene":"title",
            "scenes":[
                {"id":"title","title":"Workshop","background":[0,0,0],"geometry":geometry},
                {"id":"course","title":"Course","background":[0,0,0],"geometry":geometry},
            ]
        }))?,
    )?;
    let order = |widget, sibling, placement| {
        json!({"kind":"invoke","action":"edit_runtime_ui","edit":{
            "command":"edit_runtime_ui","document":"ui/title-ui","operation":{
                "operation":"reorder_widget","widget":widget,"sibling":sibling,"placement":placement
            }
        }})
    };
    let inspect = || json!({"kind":"inspect_ui_authoring"});
    let invoke = |action| json!({"kind":"invoke","action":action});
    let replies = request_all_with_state(
        &manifest,
        Some(&state),
        &[
            json!({"kind":"invoke","action":"create_runtime_ui","edit":{
                "command":"create_runtime_ui","scene":"title","document":"ui/title-ui",
                "font":"texture/shaped-ui-font","starter":{"kind":"title","start_scene":"course"}
            }}),
            inspect(),
            order(5, 4, "after"),
            inspect(),
            order(5, 9, "before"),
            inspect(),
            order(5, 4, "before"),
            inspect(),
            invoke("undo"),
            inspect(),
            invoke("redo"),
            inspect(),
            invoke("test_runtime_ui"),
            json!({"kind":"inspect_runtime_ui"}),
            json!({"kind":"play","command":{"operation":"stop"}}),
            invoke("save"),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply.get("error").is_some(), index == 4, "{reply}");
    }
    let before = &replies[1]["result"];
    for index in [3, 5, 9] {
        assert_eq!(replies[index]["result"], *before);
    }
    let after = &replies[7]["result"];
    assert_eq!(replies[11]["result"], *after);
    let items = |inspection: &Value| {
        inspection
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_u64().unwrap())
            .filter(|id| *id == 4 || *id == 5)
            .collect::<Vec<_>>()
    };
    assert_eq!(items(&before["preview"]["items"]), [4, 5]);
    assert_eq!(items(&after["preview"]["items"]), [5, 4]);
    let played = &replies[13]["result"];
    assert_eq!(items(&played["items"]), [5, 4]);
    assert_eq!(played["document"]["layers"][0]["focus"], 4);
    let reopened = request_all_with_state(&manifest, Some(&state), &[inspect()])?;
    assert_eq!(reopened[0]["result"]["document"], after["document"]);
    Ok(())
}

#[test]
fn runtime_ui_creation_preserves_large_indexed_scenes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    let entities: Vec<_> = (0..120)
        .map(|index| {
            json!({
                "id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},
                "transform":{"translation":[index % 12, 0, index / 12]}
            })
        })
        .collect();
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Indexed UI","default_scene":"world",
            "scenes":[{"id":"world","title":"World","background":[0,0,0],"hdr":{},
                      "geometry":{"type":"entities","entities":entities}}]
        }))?,
    )?;
    let replies = request_all_with_state(
        &manifest,
        Some(&root.path().join("state")),
        &[
            json!({"kind":"invoke","action":"create_runtime_ui","edit":{
                "command":"create_runtime_ui","scene":"world","document":"ui/world-hud",
                "font":"texture/shaped-ui-font","starter":{"kind":"hud"}
            }}),
            json!({"kind":"invoke","action":"save"}),
        ],
    )?;
    for reply in &replies {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    let project = zeph_render::Project::load_manifest(&manifest)?;
    let mut scene = zeph_render::SceneRenderer::authored(&project, 0)?;
    assert!(scene.uses_indexed_entities());
    let mut cache = zeph_render::SceneTextureCache::default();
    let mut textures = zeph_rhi::TextureSlots::default();
    scene.prepare_textures(&project, &mut cache, |_| Ok(textures.insert(())))?;
    let frame = scene.frame_at_current_pose(
        &project,
        zeph_rhi::Extent {
            width: 640,
            height: 360,
        },
        std::time::Duration::ZERO,
    )?;
    frame.with_textures(&cache, project.scenes[0].texture_id(), |frame| {
        frame.validate()?;
        assert_eq!(frame.visibility.unwrap().instance_count(), 120);
        assert!(!frame.vertices.is_empty());
        assert!(!frame.hdr_composition_draws().is_empty());
        assert!(
            frame
                .hdr_composition_draws()
                .iter()
                .all(|draw| draw.is_screen_overlay())
        );
        assert!(frame.draws.iter().all(|draw| !draw.is_screen_overlay()));
        Ok(())
    })
}
