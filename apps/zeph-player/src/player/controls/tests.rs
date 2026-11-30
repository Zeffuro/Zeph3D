use std::fs;

use winit::dpi::{PhysicalPosition, PhysicalSize};
use zeph_input::{Context, TouchControl};
use zeph_ui::{Direction, Document, menu::Command};

use super::*;

const UI: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/assets/ui/player-controls.json"
));

fn arm(controls: &mut Controls, index: usize) {
    controls.capture = Some(Capture {
        index,
        pads: None,
        touch: None,
    });
}

fn touch(id: u64, phase: TouchPhase, [x, y]: [f64; 2]) -> WindowEvent {
    WindowEvent::Touch(Touch {
        id,
        phase,
        location: PhysicalPosition::new(x, y),
        force: None,
        device_id: DeviceId::dummy(),
    })
}

fn sample(controls: &mut Controls, event: WindowEvent, menu: &Menu) -> Captured {
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    controls.sample(&event, None, Some(menu), shift, 2.0)
}

#[test]
fn player_touch_capture_persists_tap_and_reports_conflict_without_writing() -> Result<()> {
    let mut manifest: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../projects/showcase/player-controls.project.json"
    )))?;
    manifest["runtime_ui_overrides"] = serde_json::json!({
        "ui/player-controls": serde_json::from_str::<serde_json::Value>(UI)?
    });
    manifest["scenes"][0]["geometry"]["entities"][0]
        .as_object_mut()
        .unwrap()
        .remove("components");
    let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let directory = tempfile::tempdir()?;
    let settings = directory.path().join("settings.json");
    let args =
        Args::parse(["--player-settings".into(), settings.clone().into()].into_iter())?.unwrap();
    let sidecar = input_overrides::path(&settings);
    let mut controls = Controls::load(&args, &project);
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut live = input::LiveInput::new(project.input_map(), false)?;
    live.set_active(true, Duration::ZERO);
    controls.attach(&args, &project, &mut scene)?;
    let menu = scene.menu_mut().unwrap();
    menu.layout([1920.0, 1080.0], [0.0; 4])?;
    menu.command(Command::Pause)?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    menu.command(Command::Activate)?;
    let page = controls.page.unwrap();
    assert_eq!(menu.ui().layer(), page.page);
    let status = menu
        .ui()
        .items()
        .iter()
        .find(|item| item.id == page.status)
        .unwrap();
    let target = status
        .rect
        .intersect(status.clip)
        .min
        .map(|coordinate| f64::from(coordinate) + 2.0);
    let authored = project.input_map();
    let index = authored
        .bindings
        .iter()
        .position(|binding| matches!(binding.action, Action::Named(_)))
        .unwrap();

    arm(&mut controls, index);
    assert!(matches!(
        sample(&mut controls, touch(1, TouchPhase::Started, target), menu),
        Captured::Block
    ));
    let upward = [target[0], target[1] - 48.0];
    assert!(matches!(
        sample(&mut controls, touch(1, TouchPhase::Moved, upward), menu),
        Captured::Block
    ));
    let chord = sample(&mut controls, touch(1, TouchPhase::Ended, upward), menu);
    controls.finish(chord, &project, &mut scene, &mut live, Duration::ZERO);
    assert!(controls.status.contains("Move forward"));
    assert!(!sidecar.exists());
    assert_eq!(controls.map(&project), authored);

    arm(&mut controls, index);
    let menu = scene.menu().unwrap();
    assert!(matches!(
        sample(&mut controls, touch(2, TouchPhase::Started, target), menu),
        Captured::Block
    ));
    let chord = sample(&mut controls, touch(2, TouchPhase::Ended, target), menu);
    assert!(
        matches!(chord, Captured::Chord(Control::Touch(TouchControl::Tap), modifiers) if modifiers == Modifiers::default())
    );
    controls.finish(chord, &project, &mut scene, &mut live, Duration::ZERO);
    let stored: serde_json::Value = serde_json::from_slice(&fs::read(&sidecar)?)?;
    assert_eq!(stored["version"], 1);
    assert_eq!(stored["overrides"][0]["control"]["touch"], "tap");
    let expected = Binding {
        control: Control::Touch(TouchControl::Tap),
        ..authored.bindings[index]
    };
    let reloaded = Controls::load(&args, &project);
    let map = reloaded.map(&project);
    assert_eq!(map.bindings[index], expected);
    assert_eq!(live.next_frame().players[0], Default::default());
    assert_eq!(live.next_frame().context, Context::Menu);

    let mut restarted = input::LiveInput::new(map, false)?;
    let mut new_scene = SceneRenderer::new(&project, 0)?;
    restarted.set_active(true, Duration::ZERO);
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        let WindowEvent::Touch(touch) = touch(3, phase, [1919.0, 1079.0]) else {
            unreachable!();
        };
        restarted.route_touch(&mut new_scene, touch, PhysicalSize::new(1920, 1080), 2.0)?;
    }
    let frame = restarted.next_frame();
    assert!(frame.players[0].pressed(expected.action));
    assert!(frame.players[0].released(expected.action));
    assert!(!frame.players[0].held(expected.action));
    Ok(())
}

#[test]
fn player_touch_capture_uses_clipped_area_and_ignores_secondary_contacts() -> Result<()> {
    let page = PlayerControls {
        page: Layer::named("controls")?,
        bindings: 23,
        status: 25,
    };
    let mut document: Document = serde_json::from_str(UI)?;
    document.startup_layer = page.page;
    document
        .nodes
        .iter_mut()
        .find(|node| node.id == 26)
        .unwrap()
        .layout
        .clip = true;
    document
        .nodes
        .iter_mut()
        .find(|node| node.id == page.status)
        .unwrap()
        .layout
        .size = Some([730.0, 52.0]);
    let mut menu = Menu::new(document)?;
    menu.layout([960.0, 540.0], [0.0; 4])?;
    let status = menu
        .ui()
        .items()
        .iter()
        .find(|item| item.id == page.status)
        .unwrap();
    let [x, y] = status.rect.min.map(f64::from);
    let clipped = [f64::from(status.clip.max[0]) + 1.0, y + 1.0];
    assert!(
        status
            .rect
            .contains(clipped.map(|coordinate| coordinate as f32))
    );
    let inside = [x + 2.0, y + 2.0];
    let mut controls = Controls {
        path: None,
        saved: Overrides::default(),
        effective: None,
        page: Some(page),
        capture: None,
        status: String::new(),
        load_error: None,
    };

    arm(&mut controls, 0);
    assert!(matches!(
        sample(&mut controls, touch(1, TouchPhase::Started, clipped), &menu),
        Captured::Cancel
    ));
    let wheel = || WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: winit::event::MouseScrollDelta::LineDelta(0.0, 1.0),
        phase: TouchPhase::Moved,
    };
    let modifiers = Modifiers::default();
    assert!(matches!(
        controls.sample(&wheel(), Some(inside), Some(&menu), modifiers, 2.0),
        Captured::Chord(Control::Mouse(MouseControl::WheelUp), _)
    ));
    for event in [
        touch(1, TouchPhase::Ended, inside),
        touch(2, TouchPhase::Started, inside),
        WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: winit::event::ElementState::Pressed,
            button: winit::event::MouseButton::Left,
        },
        wheel(),
        touch(3, TouchPhase::Started, clipped),
        touch(3, TouchPhase::Cancelled, clipped),
        touch(2, TouchPhase::Moved, [x - 58.0, y - 50.0]),
        touch(2, TouchPhase::Moved, [x + 80.0, y]),
    ] {
        assert!(matches!(
            controls.sample(&event, Some(inside), Some(&menu), modifiers, 2.0),
            Captured::Block
        ));
    }
    let result = sample(&mut controls, touch(2, TouchPhase::Ended, inside), &menu);
    assert!(
        matches!(result, Captured::Chord(Control::Touch(TouchControl::Left), modifiers) if modifiers == Modifiers::default())
    );

    assert!(matches!(
        sample(&mut controls, touch(4, TouchPhase::Started, inside), &menu),
        Captured::Block
    ));
    assert!(matches!(
        sample(
            &mut controls,
            touch(4, TouchPhase::Cancelled, inside),
            &menu
        ),
        Captured::Cancel
    ));
    controls.cancel();
    arm(&mut controls, 0);
    assert!(matches!(
        sample(&mut controls, touch(5, TouchPhase::Started, inside), &menu),
        Captured::Block
    ));
    assert!(controls.remove_device(DeviceId::dummy()));
    assert!(!controls.capturing());
    assert!(matches!(
        sample(&mut controls, touch(5, TouchPhase::Ended, inside), &menu),
        Captured::Ignore
    ));
    Ok(())
}
