use super::*;

const ALL: Capabilities = Capabilities {
    read_positions: true,
    move_actors: true,
};
const ACTORS: [Actor; 2] = [
    Actor {
        id: 11,
        position: [1.0, 0.0, 0.0],
        movable: true,
    },
    Actor {
        id: 22,
        position: [2.0, 0.0, 0.0],
        movable: false,
    },
];

fn script(source: &str) -> Script {
    Script::new("capability-test", source, ALL).unwrap()
}

#[test]
fn batch_uses_the_host_clock_and_read_only_snapshot() {
    let mut vm = script(
        r#"
        return function(tick, actors)
            assert(#actors == 2 and actors[2][1] == 22)
            local actor = actors[1]
            local slots = 0
            for key, _ in pairs(actor) do
                assert(type(key) == "number")
                slots += 1
            end
            assert(slots == 4 and #actor == 4)
            assert(actor.id == actor[1] and actor.x == actor[2])
            assert(actor.y == actor[3] and actor.z == actor[4])
            return {{actor.id, actor.x + tick, actor.y, actor.z}}
        end
    "#,
    );
    assert_eq!(
        vm.step(5, &ACTORS).unwrap(),
        &[Command {
            id: 11,
            position: [6.0, 0.0, 0.0]
        }]
    );
    assert_eq!(vm.step(7, &ACTORS).unwrap()[0].position, [8.0, 0.0, 0.0]);
    for source in [
        "return function(_, actors) actors[1] = nil return {} end",
        "return function(_, actors) actors[1][2] = 9 return {} end",
        "return function(_, actors) actors[1].x = 9 return {} end",
        "return function() math.sin = nil return {} end",
        "return function() leaked = 9 return {} end",
    ] {
        let error = script(source).step(1, &ACTORS).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }
}

#[test]
fn sandbox_only_exports_the_explicit_environment() {
    let mut vm = script(
        r#"
        return function()
            assert(_G == nil and io == nil and os == nil and debug == nil)
            assert(require == nil and loadstring == nil and dofile == nil and loadfile == nil)
            assert(getfenv == nil and setfenv == nil and setmetatable == nil)
            assert(collectgarbage == nil and coroutine == nil and pcall == nil and xpcall == nil)
            assert(print == nil and math.random == nil and math.randomseed == nil)
            assert(math.floor(2.4) == 2 and math.sin(0) == 0)
            return {}
        end
    "#,
    );
    assert!(vm.step(1, &ACTORS).unwrap().is_empty());
    let mut random = script("return function() return {{11, math.random(), 0, 0}} end");
    assert!(random.step(1, &ACTORS).is_err());
}

#[test]
fn spawned_program_preserves_isolation_and_sandbox_limits() {
    let program = SpawnedProgram::compile(
        "spawned-pickup",
        r#"
        local count = 0
        assert(_G == nil and io == nil and os == nil and debug == nil and loadstring == nil)
        return function(tick, actors)
            count += 1
            if tick == 2 then actors[1].x = 9 end
            if tick == 3 then
                local value = "x"
                for i = 1, 24 do value ..= value end
                return {{11, #value, 0, 0}}
            end
            return {{actors[1].id, count, 0, 0}}
        end
        "#,
    )
    .unwrap();
    let mut first = Script::new_spawned(&program, ALL, None).unwrap();
    let mut second = Script::new_spawned(&program, ALL, None).unwrap();
    assert_eq!(first.step(1, &ACTORS).unwrap()[0].position[0], 1.0);
    let error = first.step(2, &ACTORS).unwrap_err().to_string();
    assert!(
        error.contains("readonly") && error.contains("spawned-pickup"),
        "{error}"
    );
    let error = first.step(3, &ACTORS).unwrap_err().to_string();
    assert!(error.contains("memory"), "{error}");
    assert_eq!(second.step(1, &ACTORS).unwrap()[0].position[0], 1.0);
}

#[test]
fn spawned_program_reports_compile_diagnostics_with_the_source_name() {
    let error = SpawnedProgram::compile("pickup\nvariant", "return function(")
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains(r"pickup\nvariant") && error.contains('1'),
        "{error}"
    );
    assert!(!error.chars().any(char::is_control), "{error}");
}

#[test]
fn speed_is_an_optional_numeric_third_argument() {
    let mut vm = script(
        r#"
        local calls = 0
        return function(...)
            calls += 1
            local tick, actors, speed = ...
            assert(tick == calls and actors[1][1] == 11)
            if speed == nil then
                assert(select('#', ...) == 2)
                return {}
            end
            assert(select('#', ...) == 3 and type(speed) == "number")
            return {{11, speed, 0, 0}}
        end
    "#,
    );
    assert!(vm.step(1, &ACTORS).unwrap().is_empty());
    assert!(matches!(
        vm.step_with_speed(2, &ACTORS, f32::NAN),
        Err(Error::InvalidSpeed)
    ));
    assert_eq!(
        vm.step_with_speed(2, &ACTORS, -2.5).unwrap(),
        &[Command {
            id: 11,
            position: [-2.5, 0.0, 0.0]
        }]
    );
}

#[test]
fn luau_properties_are_read_only() {
    let values = [("distance".into(), PropertyValue::Number(1.0))];
    for source in [
        "return function(_, _, _, p) p.distance = 8 return {} end",
        "return function(_, _, _, p) p.distance = nil return {} end",
        "return function(_, _, _, p) p.other = true return {} end",
    ] {
        let mut vm = Script::new_with_properties("properties", source, ALL, Some(&values)).unwrap();
        let error = vm.step_with_speed(1, &ACTORS, 0.0).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }

    let invalid = [("distance".into(), PropertyValue::Number(f32::NAN))];
    assert!(matches!(
        Script::new_with_properties(
            "properties",
            "return function() return {} end",
            ALL,
            Some(&invalid),
        ),
        Err(Error::InvalidPropertyNumber)
    ));
}

#[test]
fn luau_entity_properties_expose_a_stable_id_or_nil() {
    let values = [
        (
            "target".into(),
            PropertyValue::Entity(Some("scene-target_1".into())),
        ),
        ("unset".into(), PropertyValue::Entity(None)),
    ];
    let source = r#"return function(_, actors, _, p)
        assert(p.target == "scene-target_1")
        assert(p.unset == nil)
        return {{actors[1].id, 1, 2, 3}}
    end"#;
    let mut vm = Script::new_with_properties("properties", source, ALL, Some(&values)).unwrap();
    assert_eq!(
        vm.step_with_speed(1, &ACTORS, 0.0).unwrap()[0].position,
        [1.0, 2.0, 3.0]
    );
}

#[test]
fn gameplay_widget_writes_validate_with_moves_and_variables() {
    use std::collections::BTreeMap;

    use zeph_gameplay::{GameplayValue, UiWidgetState};

    let values = BTreeMap::from([("score".into(), GameplayValue::Integer(3))]);
    let widgets = BTreeMap::from([(
        "start-button".into(),
        UiWidgetState {
            visible: true,
            enabled: false,
        },
    )]);
    let run = |vm: &mut Script, tick| {
        vm.step_with_gameplay(
            tick,
            &ACTORS,
            1.0,
            GameplayInput {
                triggers: &[],
                values: &values,
                ui: &widgets,
                ui_events: &[],
                actions: None,
            },
        )
        .map(|(moves, writes)| (moves.to_vec(), writes))
    };
    let mut vm = script(
        r#"
        return function(tick, actors, _, _, context)
            local widget = context.ui['start-button']
            assert(widget.visible == true and widget.enabled == false)
            assert(context.ui.missing == nil and context.values.score == 3)
            local patch = {enabled = true}
            if tick == 1 then patch.visible = 1 end
            if tick == 3 then patch.visible = false end
            return {{actors[1].id, 8, 0, 0}}, {
                visible = false,
                values = {score = 4},
                ui = {['start-button'] = patch},
            }
        end
        "#,
    );
    assert!(matches!(run(&mut vm, 1), Err(Error::InvalidBatch(_))));
    let (moves, writes) = run(&mut vm, 2).unwrap();
    assert_eq!(
        moves,
        [Command {
            id: 11,
            position: [8.0, 0.0, 0.0]
        }]
    );
    assert_eq!(writes.visible, Some(false));
    assert_eq!(writes.values["score"].integer(), Some(4));
    assert_eq!(writes.ui["start-button"].visible, None);
    assert_eq!(writes.ui["start-button"].enabled, Some(true));
    let (_, writes) = run(&mut vm, 3).unwrap();
    assert_eq!(writes.ui["start-button"].visible, Some(false));
    assert_eq!(writes.ui["start-button"].enabled, Some(true));

    for ui in [
        "{missing = {visible = false}}",
        "{['start-button'] = {unknown = true}}",
        "{['start-button'] = {}}",
        "{['start-button'] = actors[1]}",
        "actors[1]",
    ] {
        let mut vm = script(&format!(
            "return function(_, actors) return {{{{11, 8, 0, 0}}}}, {{values = {{score = 4}}, ui = {ui}}} end"
        ));
        assert!(
            matches!(run(&mut vm, 1), Err(Error::InvalidBatch(_))),
            "{ui}"
        );
    }
    let mut vm = script(
        "return function() return {{22, 8, 0, 0}}, {ui = {['start-button'] = {visible = false}}} end",
    );
    assert!(matches!(run(&mut vm, 1), Err(Error::WriteDenied(22))));

    for mutation in [
        "context.ui['start-button'] = nil",
        "context.ui['start-button'].visible = false",
    ] {
        let mut vm = script(&format!(
            "return function(_, _, _, _, context) {mutation}; return {{}} end"
        ));
        let Err(error) = run(&mut vm, 1) else {
            panic!("accepted mutation: {mutation}");
        };
        assert!(error.to_string().contains("readonly"), "{error}");
    }
}

#[test]
fn gameplay_ui_activation_events_are_ordered_and_read_only() {
    use zeph_gameplay::UiActivation;

    let events = [
        UiActivation {
            name: "open".into(),
        },
        UiActivation {
            name: "close".into(),
        },
        UiActivation {
            name: "open".into(),
        },
    ];
    let run = |vm: &mut Script, tick, ui_events: &[UiActivation]| {
        vm.step_with_gameplay(
            tick,
            &[],
            1.0,
            GameplayInput {
                triggers: &[],
                values: &Default::default(),
                ui: &Default::default(),
                ui_events,
                actions: None,
            },
        )
        .map(|_| ())
    };
    let mut vm = script(
        r#"
        return function(tick, _, _, _, gameplay)
            local events = gameplay.ui_events
            if tick == 1 then
                assert(#events == 3)
                assert(events[1].name == 'open' and events[1].kind == 'activated')
                assert(events[2].name == 'close' and events[2].kind == 'activated')
                assert(events[3].name == 'open' and events[3].kind == 'activated')
            else
                assert(#events == 0)
            end
            return {}
        end
        "#,
    );
    run(&mut vm, 1, &events).unwrap();
    run(&mut vm, 2, &[]).unwrap();
    for mutation in ["ui_events[1] = nil", "ui_events[1].name = 'renamed'"] {
        let mut vm = script(&format!(
            "return function(_, _, _, _, gameplay) gameplay.{mutation}; return {{}} end"
        ));
        let error = run(&mut vm, 1, &events).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }
}

#[test]
fn gameplay_actions_are_indexed_by_player_and_read_only() {
    let frame: zeph_input::InputFrame = serde_json::from_str(
        r#"{"context":"gameplay","players":[
            {"held":["jump"],"pressed":[],"released":[]},
            {"held":[],"pressed":[],"released":[]},
            {"held":[],"pressed":[],"released":[]},
            {"held":[],"pressed":[{"named":"signal_beacon"}],"released":[{"named":"signal_beacon"}]}
        ]}"#,
    )
    .unwrap();
    let run = |vm: &mut Script| {
        vm.step_with_gameplay(
            1,
            &[],
            1.0,
            GameplayInput {
                triggers: &[],
                values: &Default::default(),
                ui: &Default::default(),
                ui_events: &[],
                actions: Some(&frame),
            },
        )
        .map(|_| ())
    };
    let mut vm = script(
        r#"
        return function(_, _, _, _, gameplay)
            local actions = gameplay.actions
            assert(#actions == 4 and actions[0] == nil and actions[5] == nil)
            local jump = actions[1].jump
            assert(jump.held == true and jump.pressed == false and jump.released == false)
            assert(actions[1].signal_beacon == nil and actions[2].jump == nil)
            local signal = actions[4].signal_beacon
            assert(signal.held == false and signal.pressed == true and signal.released == true)
            return {}
        end
        "#,
    );
    run(&mut vm).unwrap();
    for mutation in [
        "actions = {}",
        "actions[4] = {}",
        "actions[4].other_action = {}",
        "actions[4].signal_beacon.held = true",
    ] {
        let mut vm = script(&format!(
            "return function(_, _, _, _, gameplay) gameplay.{mutation}; return {{}} end"
        ));
        let error = run(&mut vm).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }
}

#[test]
fn read_and_write_grants_are_enforced_independently() {
    let mut read_denied = Script::new(
        "move-without-observing",
        "return function(_, a) assert(a[1][2] == nil and a[1].x == nil and a[1].y == nil and a[1].z == nil) return {{a[1].id, 6, 0, 0}} end",
        Capabilities {
            read_positions: false,
            move_actors: true,
        },
    )
    .unwrap();
    let hidden = [
        Actor {
            position: [f32::NAN; 3],
            ..ACTORS[0]
        },
        ACTORS[1],
    ];
    assert_eq!(
        read_denied.step(1, &hidden).unwrap()[0].position,
        [6.0, 0.0, 0.0]
    );

    let mut read_only = Script::new(
        "observe-only",
        "return function(_, a) assert(a[1][2] == 1) return {{a[1][1], 6, 0, 0}} end",
        Capabilities {
            read_positions: true,
            move_actors: false,
        },
    )
    .unwrap();
    assert!(matches!(
        read_only.step(1, &ACTORS),
        Err(Error::WriteDenied(11))
    ));
    for (source, denied) in [
        ("return function() return {{11,1,0,0}, {22,2,0,0}} end", 22),
        ("return function() return {{11,1,0,0}, {33,2,0,0}} end", 33),
    ] {
        assert!(
            matches!(script(source).step(1, &ACTORS), Err(Error::WriteDenied(id)) if id == denied)
        );
    }
}

#[test]
fn rejected_batch_does_not_poison_the_next_update() {
    let mut vm = script(
        "return function(tick)
        if tick == 1 then return {{11, 1, 0, 0}, {22, 2, 0, 0}} end
        return {{11, 8, 0, 0}}
    end",
    );
    assert!(matches!(vm.step(1, &ACTORS), Err(Error::WriteDenied(22))));
    assert_eq!(
        vm.step(2, &ACTORS).unwrap(),
        &[Command {
            id: 11,
            position: [8.0, 0.0, 0.0]
        }]
    );
}

#[test]
fn malformed_rows_and_snapshots_cannot_reach_the_world() {
    for source in [
        "return function() return 7 end",
        "return function() return {[2] = {11,0,0,0}} end",
        "return function() return {{11,0,0,0}, extra=42} end",
        "return function() return {{11,0,0,0,1}} end",
        "return function() return {{'11',0,0,0}} end",
        "return function() return {{11,101,0,0}} end",
        "return function() return {{11,0/0,0,0}} end",
        "return function() return {{11,0,0,0}, {11,1,0,0}} end",
    ] {
        assert!(
            matches!(script(source).step(1, &ACTORS), Err(Error::InvalidBatch(_))),
            "{source}"
        );
    }
    let mut vm = script("return function() return {} end");
    assert!(matches!(
        vm.step(MAX_SAFE_TICK + 1, &ACTORS),
        Err(Error::InvalidTick)
    ));
    assert!(matches!(
        vm.step(0, &[ACTORS[0]; 2]),
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        vm.step(0, &[ACTORS[0]; MAX_ACTORS + 1]),
        Err(Error::InvalidInput)
    ));
    assert!(vm.step(1, &ACTORS).unwrap().is_empty());
    assert!(matches!(
        Script::new("bad", "\0text", ALL),
        Err(Error::InvalidSource)
    ));
}

#[test]
fn bootstrap_and_update_each_have_execution_budgets() {
    let initializer = Script::new(
        "budget",
        "local s = 0 for i = 1, 2000000 do s += i end return function() return {{11, s % 10, 0, 0}} end",
        ALL,
    );
    let Err(initializer) = initializer else {
        panic!("bootstrap exceeded its intended budget");
    };
    assert!(
        initializer.to_string().contains(BUDGET_ERROR),
        "{initializer}"
    );
    let mut vm = script(
        "return function(tick)
        local s = 0
        if tick == 1 then for i = 1, 2000000 do s += i end end
        return {{11, s % 10, 0, 0}}
    end",
    );
    let update = vm.step(1, &ACTORS).unwrap_err();
    assert!(update.to_string().contains(BUDGET_ERROR), "{update}");
    assert_eq!(vm.step(2, &ACTORS).unwrap()[0].position, [0.0; 3]);
}

#[test]
fn vm_allocation_limit_interrupts_transient_heap_growth() {
    let mut vm = script(
        r#"
        return function(tick)
            if tick ~= 1 then return {} end
            local value = "x"
            for i = 1, 24 do value ..= value end
            return {{11, #value % 10, 0, 0}}
        end
    "#,
    );
    let error = vm.step(1, &ACTORS).unwrap_err().to_string();
    assert!(error.contains("memory"), "{error}");
    assert!(vm.step(2, &ACTORS).unwrap().is_empty());
}

#[test]
fn script_errors_keep_terminal_control_characters_out_of_diagnostics() {
    let mut vm = script(r#"return function() error("\027[2J\nnext line") end"#);
    let error = vm.step(1, &ACTORS).unwrap_err().to_string();
    assert!(error.contains("[2J"), "{error}");
    assert!(!error.chars().any(char::is_control), "{error}");
}
