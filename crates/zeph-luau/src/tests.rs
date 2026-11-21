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
            return {{actor[1], actor[2] + tick, actor[3], actor[4]}}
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
fn read_and_write_grants_are_enforced_independently() {
    let mut read_denied = Script::new(
        "move-without-observing",
        "return function(_, a) assert(a[1][2] == nil) return {{a[1][1], 6, 0, 0}} end",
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
