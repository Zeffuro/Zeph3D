use std::collections::{BTreeMap, BTreeSet};

use super::*;

#[test]
fn navigation_bake_control_round_trips_saved_mask_and_history() -> Result<()> {
    let root = tempfile::tempdir()?;
    write_fixture(&root.path().join("project.json"))?;
    let invoke = |action| json!({"kind":"invoke","action":action});
    let inspect = || json!({"kind":"inspect_navigation_bake"});
    let edit = |action, args: Value| {
        let mut edit = args;
        edit["scene"] = json!("workshop");
        edit["command"] = json!(action);
        json!({"kind":"invoke","action":action,"edit":edit})
    };
    let commands = [
        ("initial", inspect()),
        ("disabled", invoke("bake_navigation")),
        (
            "terrain",
            edit(
                "set_terrain",
                json!({"terrain": zeph_render::TerrainSettings::default()}),
            ),
        ),
        (
            "settings",
            edit(
                "set_navigation",
                json!({"navigation": {
                    "grid": {"width": 5, "height": 5, "origin": [-2, -2], "cell_size": 1},
                    "units": ["root"], "speed": 3.0, "seed": 1,
                    "bake": {"max_slope_degrees": 25.0, "agent_radius": 0.0}
                }}),
            ),
        ),
        ("unbuilt", inspect()),
        ("bake", invoke("bake_navigation")),
        ("ready", inspect()),
        (
            "sculpt",
            edit(
                "sculpt_terrain",
                json!({"brush":{"center":[2,2],"radius":0.125,"amount":1}}),
            ),
        ),
        ("stale", inspect()),
        ("rebuild", edit("bake_navigation", json!({}))),
        ("rebuilt", inspect()),
        ("undo", invoke("undo")),
        ("undone", inspect()),
        ("redo", invoke("redo")),
        ("redone", inspect()),
        ("save", invoke("save")),
    ];
    let requests: Vec<_> = commands
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    let replies = request_all(root.path(), &requests)?;
    let mut results = BTreeMap::new();
    for ((name, _), reply) in commands.into_iter().zip(&replies) {
        if name == "disabled" {
            assert!(
                reply["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("Add a navigation board")),
                "{reply}"
            );
        } else {
            assert!(reply.get("error").is_none(), "{name} {reply}");
            results.insert(name, &reply["result"]);
        }
    }

    assert_eq!(results["initial"]["status"], "disabled");
    assert_eq!(results["unbuilt"]["status"], "needs_bake");
    assert_eq!(results["ready"]["status"], "ready");
    assert_eq!(results["ready"]["effective_grid"]["width"], 16);
    assert_eq!(results["ready"]["bake"]["data"]["blocked"], json!([]));
    assert_eq!(results["stale"]["status"], "stale");
    assert_eq!(results["stale"]["bake"], results["ready"]["bake"]);
    assert_eq!(results["rebuilt"]["status"], "ready");
    assert!(
        results["rebuilt"]["bake"]["data"]["blocked"]
            .as_array()
            .is_some_and(|cells| !cells.is_empty())
    );
    assert_eq!(results["undone"], results["stale"]);
    assert_eq!(results["redone"], results["rebuilt"]);

    let reopened = request_all(
        root.path(),
        &[
            inspect(),
            edit(
                "sculpt_terrain",
                json!({"brush":{"center":[0,0],"radius":0.125,"amount":1}}),
            ),
            inspect(),
            invoke("bake_navigation"),
            inspect(),
            invoke("undo"),
            inspect(),
        ],
    )?;
    for (index, reply) in reopened.iter().enumerate() {
        assert_eq!(reply.get("error").is_some(), index == 3, "{reply}");
    }
    assert_eq!(&reopened[0]["result"], results["rebuilt"]);
    assert_eq!(reopened[2]["result"]["status"], "stale");
    assert!(
        reopened[3]["error"]
            .as_str()
            .is_some_and(|error| error.contains("blocked cell")),
        "{}",
        reopened[3]
    );
    assert_eq!(reopened[4]["result"], reopened[2]["result"]);
    assert_eq!(reopened[6]["result"], reopened[0]["result"]);
    Ok(())
}

#[test]
fn navigation_orders_keep_play_isolated_and_reject_unreachable_groups_atomically() -> Result<()> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let play = |operation| json!({"kind":"play","command":{"operation":operation}});
    let advance = |ticks| json!({"kind":"play","command":{"operation":"advance","ticks":ticks}});
    let inspect = || json!({"kind":"inspect_play_frame"});
    let order = |command| json!({"kind":"navigation_order","command":command});
    let move_to =
        |x, z, queued| order(json!({"type":"move","destination":{"x":x,"z":z},"queued":queued}));
    let menu = |operation| json!({"kind":"runtime_ui","command":{"operation":operation}});
    let commands = [
        (
            "scene",
            json!({"kind":"select_scene","scene":"navigation-course"}),
        ),
        ("before", json!({"kind":"inspect"})),
        ("start", play("start")),
        ("pause", play("pause")),
        ("select", order(json!({"type":"select_all"}))),
        ("move", move_to(12, 7, false)),
        ("route", inspect()),
        ("queue", move_to(10, 10, true)),
        ("queued", inspect()),
        ("isolated", move_to(13, 2, false)),
        ("rejected", inspect()),
        ("advance", advance(25)),
        ("in_motion", inspect()),
        ("replace", move_to(1, 9, false)),
        ("replaced", inspect()),
        (
            "retire",
            order(json!({"type":"set_unit_enabled","unit":"unit-six","enabled":false})),
        ),
        ("menu", menu("pause")),
        ("retired", inspect()),
        ("blocked", move_to(12, 7, false)),
        ("frozen_step", play("step")),
        ("frozen", inspect()),
        ("back", menu("back")),
        ("finish", advance(240)),
        ("arrived", inspect()),
        ("stop", play("stop")),
        ("after", json!({"kind":"inspect"})),
    ];
    let requests: Vec<_> = commands
        .iter()
        .map(|(_, request)| request.clone())
        .collect();
    let replies = request_all(&path, &requests)?;
    let mut results = BTreeMap::new();
    for ((name, _), reply) in commands.into_iter().zip(&replies) {
        if name == "blocked" {
            assert!(
                reply["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("owns input")),
                "{reply}"
            );
        } else {
            assert!(reply.get("error").is_none(), "{name} {reply}");
            results.insert(name, &reply["result"]);
        }
    }

    let board = |name| &results[name]["navigation"];
    let units = |name| board(name)["units"].as_array().unwrap();
    let route = board("route");
    assert_eq!(route["selected"], 6);
    assert_eq!(route["accepted_moves"], 1);
    let goals: BTreeSet<_> = units("route")
        .iter()
        .map(|unit| unit["destination"].to_string())
        .collect();
    assert_eq!(goals.len(), 6);
    for unit in units("route") {
        let waypoints = unit["route"].as_array().unwrap();
        assert!(waypoints.iter().any(|cell| cell["x"] == 7));
        assert!(
            waypoints
                .iter()
                .filter(|cell| cell["x"] == 7)
                .all(|cell| cell["z"].as_u64().unwrap() >= 9)
        );
    }
    assert_eq!(board("queued")["queued_orders"], 12);
    assert_eq!(units("queued"), units("rejected"));
    assert_eq!(board("rejected")["rejected_moves"], 1);
    assert!(
        board("rejected")["last_move_error"]
            .as_str()
            .unwrap()
            .contains("cannot be reached")
    );

    assert!(
        units("in_motion")
            .iter()
            .zip(units("route"))
            .all(|(moved, start)| moved["position"] != start["position"])
    );
    assert!(
        units("replaced")
            .iter()
            .all(|unit| unit["queued_orders"] == 1)
    );
    assert_eq!(board("replaced")["accepted_moves"], 3);
    let retired = &units("retired")[5];
    assert_eq!(retired["id"], "unit-six");
    assert_eq!(retired["enabled"], false);
    assert_eq!(retired["selected"], false);
    assert_eq!(retired["queued_orders"], 0);
    assert_eq!(board("retired"), board("frozen"));
    assert_eq!(board("arrived")["queued_orders"], 0);
    assert_eq!(board("arrived")["tick"], 265);
    assert_eq!(results["before"]["scene"], results["after"]["scene"]);
    assert_eq!(results["after"]["revision"], 0);
    assert_eq!(results["after"]["dirty"], false);
    Ok(())
}
