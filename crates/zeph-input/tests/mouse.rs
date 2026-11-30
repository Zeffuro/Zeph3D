use anyhow::Result;
use zeph_input::{
    Action, ActionMap, Binding, Context, Control, Event, Modifiers, MouseControl, Router,
};

#[test]
fn mouse_chords_share_actions_and_clear_without_leaking_edges() -> Result<()> {
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let mut map = ActionMap::default();
    let binding = Binding {
        action: Action::Jump,
        context: Context::Gameplay,
        control: Control::Mouse(MouseControl::Middle),
        modifiers: shift,
    };
    map.bindings.extend([
        binding,
        Binding {
            control: Control::Mouse(MouseControl::WheelLeft),
            ..binding
        },
        Binding {
            action: Action::Ability,
            control: Control::Mouse(MouseControl::WheelUp),
            ..binding
        },
    ]);
    let map: ActionMap = serde_json::from_str(&serde_json::to_string(&map)?)?;
    let mut router = Router::new(&map)?;
    assert!(!router.has_mouse_binding(MouseControl::Middle, Modifiers::default()));
    assert!(router.has_mouse_binding(MouseControl::Middle, shift));
    router.mouse_button(MouseControl::Middle, true, shift)?;
    router.mouse_wheel(MouseControl::WheelLeft, shift)?;
    router.mouse_wheel(MouseControl::WheelUp, shift)?;
    let frame = router.next_tick();
    let state = &frame.players[0];
    assert!(
        state.held(Action::Jump) && state.pressed(Action::Jump) && !state.released(Action::Jump)
    );
    assert!(
        !state.held(Action::Ability)
            && state.pressed(Action::Ability)
            && state.released(Action::Ability)
    );

    router.mouse_modifiers(Modifiers::default())?;
    assert!(router.next_tick().players[0].released(Action::Jump));
    router.mouse_modifiers(shift)?;
    assert!(router.next_tick().players[0].pressed(Action::Jump));
    router.event(Event::SetContext {
        context: Context::Menu,
    })?;
    router.event(Event::SetContext {
        context: Context::Gameplay,
    })?;
    router.mouse_modifiers(Modifiers::default())?;
    router.mouse_modifiers(shift)?;
    assert_eq!(router.pending().players[0], Default::default());
    router.mouse_button(MouseControl::Middle, false, shift)?;
    router.mouse_button(MouseControl::Middle, true, shift)?;
    assert!(router.pending().players[0].pressed(Action::Jump));
    router.clear_mouse();
    assert_eq!(router.next_tick().players[0], Default::default());
    Ok(())
}

#[test]
fn wheel_directions_include_independent_axes_and_ignore_nonfinite_motion() {
    use MouseControl::*;
    assert_eq!(
        MouseControl::wheel(4.0, 1.0),
        [Some(WheelUp), Some(WheelLeft)]
    );
    assert_eq!(
        MouseControl::wheel(-4.0, -1.0),
        [Some(WheelDown), Some(WheelRight)]
    );
    assert_eq!(MouseControl::wheel(f64::NAN, f64::INFINITY), [None, None]);
    assert_eq!(MouseControl::wheel(0.0, -0.0), [None, None]);
}
