use anyhow::Result;
use zeph_input::{
    Action, ActionMap, Binding, Context, Control, Event, Modifiers, Router, TouchControl,
    TouchGesture,
};

#[test]
fn touch_recording_selects_the_first_dominant_drag_without_changing_diagonal_input() {
    let mut gesture = TouchGesture::new([300.0, 200.0]);
    assert_eq!(gesture.moved([346.0, 170.0], 2.0), [false; 4]);
    assert_eq!(
        gesture.moved([348.0, 146.0], 2.0),
        [false, true, true, false]
    );
    assert_eq!(
        gesture.moved([220.0, 275.0], 2.0),
        [true, false, false, true]
    );
    assert_eq!(gesture.finish([302.0, 198.0], 2.0), Some(TouchControl::Up));

    let mut gesture = TouchGesture::new([0.0, 0.0]);
    assert_eq!(
        gesture.moved([-24.0, 24.0], 1.0),
        [true, false, false, true]
    );
    assert_eq!(gesture.finish([-24.0, 24.0], 1.0), Some(TouchControl::Left));
}

#[test]
fn touch_tap_requires_valid_owned_motion_inside_the_dead_zone() {
    let origin = [10.0, 10.0];
    assert_eq!(
        TouchGesture::new(origin).finish([33.0, 5.0], 1.0),
        Some(TouchControl::Tap)
    );
    assert_eq!(TouchGesture::new(origin).finish([34.0, 10.0], 1.0), None);
    assert_eq!(TouchGesture::new(origin).finish(origin, 0.0), None);
    let mut gesture = TouchGesture::new(origin);
    assert_eq!(gesture.moved([f64::NAN, 0.0], 1.0), [false; 4]);
    assert_eq!(gesture.finish(origin, 1.0), None);
}

#[test]
fn menu_touch_classifies_the_lift_and_preserves_the_first_direction() {
    use TouchControl::{Right, Tap, Up};

    let origin = [100.0, 150.0];
    assert_eq!(
        TouchGesture::new(origin).finish_menu([147.0, 150.0], 2.0),
        Some(Tap)
    );
    assert_eq!(
        TouchGesture::new(origin).finish_menu([148.0, 150.0], 2.0),
        Some(Right)
    );
    let mut gesture = TouchGesture::new(origin);
    gesture.moved([140.0, 90.0], 1.0);
    assert_eq!(gesture.finish_menu([200.0, 150.0], 1.0), Some(Up));
}

#[test]
fn bound_touch_tap_round_trips_and_emits_one_complete_pulse() -> Result<()> {
    let mut map = ActionMap::default();
    let control = Control::Touch(TouchControl::Tap);
    assert!(
        !map.bindings
            .iter()
            .any(|binding| binding.control == control)
    );
    map.bindings.push(Binding {
        action: Action::Jump,
        context: Context::Gameplay,
        control,
        modifiers: Modifiers::default(),
    });
    let map: ActionMap = serde_json::from_str(&serde_json::to_string(&map)?)?;
    let mut router = Router::new(&map)?;
    router.touch_tap()?;
    let state = &router.next_tick().players[0];
    assert!(
        state.pressed(Action::Jump) && state.released(Action::Jump) && !state.held(Action::Jump)
    );
    assert_eq!(router.next_tick().players[0], Default::default());
    router.event(Event::SetContext {
        context: Context::Menu,
    })?;
    router.touch_tap()?;
    assert_eq!(router.next_tick().players[0], Default::default());
    Ok(())
}
