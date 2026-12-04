use zeph_gameplay::runtime_entities::{
    RayError, RayHit3d, RayQuery3d, RuntimeEntity, host,
    visual_pointer_events::{Event, Phase},
};

use crate::{Capabilities, GameplayInput, Script};

struct Queries<'a>(&'a [Event]);

impl host::QueryContext for Queries<'_> {
    fn cast_ray_3d(&self, _: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        Err(RayError::Unavailable)
    }

    fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]> {
        (entity.opaque() == 42).then_some([1., 2., 3.])
    }

    fn set_outline_enabled(&self, _: RuntimeEntity, _: bool) -> bool {
        false
    }

    fn has_visual_pointer_source(&self) -> bool {
        true
    }

    fn visual_pointer_event(&self, index: usize) -> Option<Event> {
        self.0.get(index).copied()
    }
}

fn events() -> [Event; 2] {
    [
        Event {
            phase: Phase::Exited,
            entity: None,
        },
        Event {
            phase: Phase::Entered,
            entity: RuntimeEntity::from_opaque(42),
        },
    ]
}

fn run(vm: &mut Script, tick: u64) -> Result<(), crate::Error> {
    vm.step_with_gameplay(
        tick,
        &[],
        1.0,
        GameplayInput {
            triggers: &[],
            values: &Default::default(),
            ui: &Default::default(),
            ui_events: &[],
            actions: None,
        },
    )
    .map(|_| ())
}

#[test]
fn luau_visual_pointer_events_keep_order_and_exits_without_handles() -> Result<(), crate::Error> {
    let mut vm = Script::new(
        "visual-pointer-events",
        r#"
        local empty
        return function(tick, _, _, _, gameplay)
            local rows = gameplay.visual_pointer_events
            assert(#gameplay.triggers == 0 and #gameplay.ui_events == 0)
            if tick == 2 then
                assert(#rows == 2)
                assert(rows[1].phase == "exited" and rows[1].entity == nil)
                assert(rows[2].phase == "entered" and rows[2].entity:translation().y == 2)
            else
                assert(#rows == 0 and (empty == nil or empty == rows))
                empty = rows
            end
            return {}
        end
        "#,
        Capabilities::default(),
    )?;
    host::with_queries(&Queries(&[]), || run(&mut vm, 1))?;
    host::with_queries(&Queries(&events()), || run(&mut vm, 2))?;
    host::with_queries(&Queries(&[]), || run(&mut vm, 3))?;
    run(&mut vm, 4)?;
    Ok(())
}

#[test]
fn luau_visual_pointer_events_and_their_rows_are_read_only() -> Result<(), crate::Error> {
    for mutation in ["[1] = nil", "[1].phase = 'entered'", "[2].entity = nil"] {
        let source = format!(
            "return function(_, _, _, _, g) g.visual_pointer_events{mutation} return {{}} end"
        );
        let mut vm = Script::new("visual-pointer-readonly", &source, Capabilities::default())?;
        let error = host::with_queries(&Queries(&events()), || run(&mut vm, 1)).unwrap_err();
        assert!(error.to_string().contains("readonly"), "{error}");
    }
    Ok(())
}
