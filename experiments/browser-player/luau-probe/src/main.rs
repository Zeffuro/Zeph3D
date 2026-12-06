use zeph_gameplay::runtime_entities::{RayError, RayHit3d, RayQuery3d, RuntimeEntity, host};
use zeph_luau::{Actor, Capabilities, Command, Error, Script};

const ACTORS: [Actor; 2] = [
    Actor {
        id: 11,
        position: [40.0, 7.0, -4.0],
        movable: true,
    },
    Actor {
        id: 22,
        position: [0.0, 0.0, 0.0],
        movable: false,
    },
];
const MOVE: Capabilities = Capabilities {
    read_positions: true,
    move_actors: true,
};
const TYPED_MOVE: Command = Command {
    id: 11,
    position: [42.0, 7.0, -4.0],
};
const BUDGET_ERROR: &str = "Luau execution budget exhausted";

#[repr(u32)]
enum Failure {
    UnknownScenario = 1,
    TypedInit = 10,
    TypedUpdate = 11,
    SandboxInit = 20,
    SandboxRead = 21,
    GlobalWrite = 22,
    MathWrite = 23,
    SnapshotWrite = 24,
    ActorWrite = 25,
    ImmovableActor = 26,
    SandboxRecovery = 27,
    RestrictedInit = 28,
    RestrictedRead = 29,
    RestrictedMove = 30,
    BootstrapBudget = 40,
    BudgetInit = 41,
    UpdateBudget = 42,
    BudgetRecovery = 43,
    HeapInit = 50,
    HeapWithinLimit = 51,
    HeapExhaustion = 52,
    HeapRecovery = 53,
    QueryScope = 60,
}

type ProbeResult = Result<(), Failure>;

#[unsafe(no_mangle)]
pub extern "C" fn zeph_luau_probe(scenario: u32) -> u32 {
    let result = match scenario {
        0 => typed_update(),
        1 => sandbox(),
        2 => safepoint_budget(),
        3 => heap_limit(),
        4 => query_scope(),
        _ => Err(Failure::UnknownScenario),
    };
    match result {
        Ok(()) => 0,
        Err(failure) => failure as u32,
    }
}

fn main() {}

fn query_scope() -> ProbeResult {
    struct Scope([f32; 3]);

    impl host::QueryContext for Scope {
        fn cast_ray_3d(&self, ray: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
            if ray.origin != [0.0; 3] || ray.direction != [1.0, 0.0, 0.0] || ray.distance != 8.0 {
                return Err(RayError::InvalidQuery);
            }
            Ok(Some(RayHit3d {
                entity: RuntimeEntity::from_opaque(11),
                position: self.0,
                normal: [-1.0, 0.0, 0.0],
                distance: self.0[0],
            }))
        }

        fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]> {
            (entity.opaque() == 11).then_some(self.0)
        }

        fn set_outline_enabled(&self, _: RuntimeEntity, _: bool) -> bool {
            false
        }
    }

    let source = r#"
        local retained
        return function(tick)
            local hit, message = physics.raycast3d({x=0, y=0, z=0}, {x=1, y=0, z=0}, 8)
            if tick == 4 then
                assert(hit == nil and message == "scene ray queries are unavailable")
                assert(retained:translation() == nil)
            else
                local expected = if tick == 2 then 4 else 1
                assert(message == nil and hit.position.x == expected and hit.distance == expected)
                retained = hit.entity
                assert(retained:translation().x == expected)
            end
            return {}
        end
    "#;
    let mut vm = new_script(
        "browser-query-scope",
        source,
        Capabilities::default(),
        Failure::QueryScope,
    )?;
    let outer = Scope([1.0, 2.0, 3.0]);
    let inner = Scope([4.0, 5.0, 6.0]);
    let mut step = |tick| expect_batch(vm.step(tick, &ACTORS), &[], Failure::QueryScope);
    host::with_queries(&outer, || {
        step(1)?;
        host::with_queries(&inner, || step(2))?;
        step(3)
    })?;
    step(4)
}

fn typed_update() -> ProbeResult {
    let source = r#"
        type Actor = { id: number, x: number, y: number, z: number }
        return function(tick: number, actors: {Actor}): {{number}}
            local actor: Actor = actors[1]
            return {{actor.id, actor.x + tick, actor.y, actor.z}}
        end
    "#;
    let mut vm = new_script("browser-typed", source, MOVE, Failure::TypedInit)?;
    expect_batch(vm.step(2, &ACTORS), &[TYPED_MOVE], Failure::TypedUpdate)
}

fn sandbox() -> ProbeResult {
    let source = r#"
        assert(_G == nil and io == nil and os == nil and debug == nil and require == nil)
        assert(loadstring == nil and dofile == nil and loadfile == nil and print == nil)
        assert(getfenv == nil and setfenv == nil and setmetatable == nil and rawset == nil)
        assert(collectgarbage == nil and coroutine == nil and pcall == nil and xpcall == nil)
        assert(window == nil and document == nil and navigator == nil and globalThis == nil)
        assert(fetch == nil and XMLHttpRequest == nil and WebSocket == nil and process == nil)
        assert(math.random == nil and math.randomseed == nil and math.sin(0) == 0)
        return function(tick, actors)
            if tick == 2 then leaked = 9 end
            if tick == 3 then math.floor = nil end
            if tick == 4 then actors[1] = nil end
            if tick == 5 then actors[1].x = 9 end
            if tick == 6 then return {{actors[2].id, 1, 0, 0}} end
            local actor = actors[1]
            assert(leaked == nil)
            return {{actor.id, actor.x + math.floor(2.4), actor.y, actor.z}}
        end
    "#;
    let mut vm = new_script("browser-sandbox", source, MOVE, Failure::SandboxInit)?;
    expect_batch(vm.step(1, &ACTORS), &[TYPED_MOVE], Failure::SandboxRead)?;
    for (tick, failure) in [
        (2, Failure::GlobalWrite),
        (3, Failure::MathWrite),
        (4, Failure::SnapshotWrite),
        (5, Failure::ActorWrite),
    ] {
        expect_error(
            vm.step(tick, &ACTORS),
            |error| is_vm_error(error, "update", "attempt to modify a readonly table"),
            failure,
        )?;
    }
    expect_error(
        vm.step(6, &ACTORS),
        |error| matches!(error, Error::WriteDenied(22)),
        Failure::ImmovableActor,
    )?;
    expect_batch(vm.step(7, &ACTORS), &[TYPED_MOVE], Failure::SandboxRecovery)?;

    let restricted_source = r#"
        return function(tick, actors)
            local actor = actors[1]
            assert(actor.id == 11 and #actor == 1)
            assert(actor.x == nil and actor.y == nil and actor.z == nil)
            if tick == 1 then return {} end
            return {{actor.id, 42, 0, 0}}
        end
    "#;
    let mut restricted = new_script(
        "browser-no-grants",
        restricted_source,
        Capabilities::default(),
        Failure::RestrictedInit,
    )?;
    expect_batch(restricted.step(1, &ACTORS), &[], Failure::RestrictedRead)?;
    expect_error(
        restricted.step(2, &ACTORS),
        |error| matches!(error, Error::WriteDenied(11)),
        Failure::RestrictedMove,
    )
}

fn safepoint_budget() -> ProbeResult {
    let bootstrap = r#"
        local sum = 0
        for i = 1, 2000000 do sum += i end
        return function() return {{11, sum % 10, 0, 0}} end
    "#;
    expect_error(
        Script::new("browser-bootstrap-budget", bootstrap, MOVE),
        |error| is_vm_error(error, "initialize script", BUDGET_ERROR),
        Failure::BootstrapBudget,
    )?;

    let update = r#"
        return function(tick)
            local sum = 0
            if tick == 1 then
                for i = 1, 2000000 do sum += i end
            else
                for i = 1, 8 do sum += i end
            end
            return {{11, sum % 100, 0, 0}}
        end
    "#;
    let mut vm = new_script("browser-update-budget", update, MOVE, Failure::BudgetInit)?;
    expect_error(
        vm.step(1, &ACTORS),
        |error| is_vm_error(error, "update", BUDGET_ERROR),
        Failure::UpdateBudget,
    )?;
    expect_batch(
        vm.step(2, &ACTORS),
        &[Command {
            id: 11,
            position: [36.0, 0.0, 0.0],
        }],
        Failure::BudgetRecovery,
    )
}

fn heap_limit() -> ProbeResult {
    let source = r#"
        return function(tick)
            local doublings = if tick == 2 then 24 else 16
            local value = "x"
            for i = 1, doublings do value ..= value end
            return {{11, #value / 1024, 0, 0}}
        end
    "#;
    let mut vm = new_script("browser-heap", source, MOVE, Failure::HeapInit)?;
    let expected = [Command {
        id: 11,
        position: [64.0, 0.0, 0.0],
    }];
    expect_batch(vm.step(1, &ACTORS), &expected, Failure::HeapWithinLimit)?;
    expect_error(
        vm.step(2, &ACTORS),
        |error| is_vm_error(error, "update", "memory error:"),
        Failure::HeapExhaustion,
    )?;
    expect_batch(vm.step(3, &ACTORS), &expected, Failure::HeapRecovery)
}

fn new_script(
    name: &str,
    source: &str,
    caps: Capabilities,
    failure: Failure,
) -> Result<Script, Failure> {
    Script::new(name, source, caps).map_err(|error| {
        eprintln!("{error}");
        failure
    })
}

fn expect_batch(
    result: Result<&[Command], Error>,
    expected: &[Command],
    failure: Failure,
) -> ProbeResult {
    match result {
        Ok(actual) if actual == expected => return Ok(()),
        Ok(actual) => eprintln!("expected command batch {expected:?}, received {actual:?}"),
        Err(error) => eprintln!("{error}"),
    }
    Err(failure)
}

fn expect_error<T>(
    result: Result<T, Error>,
    check: impl FnOnce(&Error) -> bool,
    failure: Failure,
) -> ProbeResult {
    match result {
        Err(error) if check(&error) => return Ok(()),
        Err(error) => eprintln!("unexpected error: {error}"),
        Ok(_) => eprintln!("unexpected success"),
    }
    Err(failure)
}

fn is_vm_error(error: &Error, expected_phase: &str, marker: &str) -> bool {
    matches!(error, Error::Vm { phase, detail } if *phase == expected_phase && detail.contains(marker))
}
