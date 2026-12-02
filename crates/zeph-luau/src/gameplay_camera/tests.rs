use std::collections::BTreeMap;

use zeph_gameplay::{CatalogDraft, CatalogItem, GameplayCatalog, GameplayValue};

use crate::{
    Actor, CameraCommand, CameraInput, Capabilities, Command, Error, GameplayExtensions,
    GameplayInput, GameplayWrites, Script,
};

const ACTOR: Actor = Actor {
    id: 11,
    position: [1.0, 0.0, 0.0],
    movable: true,
};

fn script(source: &str) -> Script {
    Script::new(
        "camera-test",
        source,
        Capabilities {
            read_positions: true,
            move_actors: true,
        },
    )
    .unwrap()
}

fn step(
    vm: &mut Script,
    tick: u64,
    active: bool,
    scripted: bool,
    can_request: bool,
) -> Result<(&[Command], GameplayWrites), Error> {
    vm.step_with_gameplay_extensions(
        tick,
        &[ACTOR],
        1.0,
        GameplayInput {
            triggers: &[],
            values: &BTreeMap::from([("score".into(), GameplayValue::Integer(3))]),
            ui: &BTreeMap::new(),
            ui_events: &[],
            actions: None,
        },
        GameplayExtensions {
            camera: Some(CameraInput {
                views: &["overlook".into()],
                has_target: &|id| id == "relay-marker",
                active,
                scripted,
                can_request,
            }),
            ..Default::default()
        },
    )
}

#[test]
fn camera_snapshot_is_read_only_and_shot_writes_are_typed() {
    let mut vm = script(
        r#"
        local previous
        return function(tick, _, _, _, gameplay)
            local camera = gameplay.camera
            assert(camera.can_request)
            if tick == 1 then
                assert(camera.active == false and camera.scripted == false)
                previous = camera
                return {}, {camera = {action = "play", view = "overlook"}}
            elseif tick == 2 then
                assert(camera.active and camera.scripted and previous.active == false)
                return {}, {camera = {action = "return"}}
            end
            return {}, {camera = {action = "play", view = "overlook", hold_ticks = 600.0,
                return_ticks = 0, face = "relay-marker"}}
        end
        "#,
    );
    assert_eq!(
        step(&mut vm, 1, false, false, true).unwrap().1.camera,
        Some(CameraCommand::Play {
            view: "overlook".into(),
            hold_ticks: 120,
            return_ticks: 45,
            face: None,
        })
    );
    assert_eq!(
        step(&mut vm, 2, true, true, true).unwrap().1.camera,
        Some(CameraCommand::Return)
    );
    assert_eq!(
        step(&mut vm, 3, false, false, true).unwrap().1.camera,
        Some(CameraCommand::Play {
            view: "overlook".into(),
            hold_ticks: 600,
            return_ticks: 0,
            face: Some("relay-marker".into()),
        })
    );

    for mutation in [
        "gameplay.camera = nil",
        "gameplay.camera.can_request = true",
    ] {
        let mut vm = script(&format!(
            "return function(_, _, _, _, gameplay) {mutation}; return {{}} end"
        ));
        let error = step(&mut vm, 1, false, false, false).err().unwrap();
        assert!(error.to_string().contains("readonly"), "{error}");
    }
}

#[test]
fn camera_requests_require_a_slot_and_valid_shot_state() {
    let play =
        r#"return function() return {}, {camera = {action = "play", view = "overlook"}} end"#;
    let early_return = r#"return function() return {}, {camera = {action = "return"}} end"#;
    for (source, active, scripted, can_request, reason) in [
        (
            play,
            false,
            false,
            false,
            "camera requests are disabled for this update",
        ),
        (
            early_return,
            true,
            true,
            false,
            "camera requests are disabled for this update",
        ),
        (play, true, false, true, "a camera shot is already active"),
        (
            early_return,
            true,
            false,
            true,
            "no scripted camera shot is active",
        ),
        (
            early_return,
            false,
            false,
            true,
            "no scripted camera shot is active",
        ),
    ] {
        assert!(matches!(
            step(&mut script(source), 1, active, scripted, can_request),
            Err(Error::InvalidBatch(message)) if message == reason
        ));
    }
}

#[test]
fn malformed_camera_requests_reject_the_entire_write_batch() {
    for camera in [
        "true",
        "actors[1]",
        "{}",
        "{action = 'follow'}",
        "{action = 'return', face = 'relay-marker'}",
        "{action = 'play'}",
        "{action = 'play', view = 1}",
        "{action = 'play', view = 'other'}",
        "{action = 'play', view = 'overlook', [1] = true}",
        "{action = 'play', view = 'overlook', blend = true}",
        "{action = 'play', view = 'overlook', face = 'ungranted-marker'}",
        "{action = 'play', view = 'overlook', face = true}",
        "{action = 'play', view = 'overlook', hold_ticks = '2'}",
        "{action = 'play', view = 'overlook', hold_ticks = 0}",
        "{action = 'play', view = 'overlook', hold_ticks = 601}",
        "{action = 'play', view = 'overlook', hold_ticks = 1.5}",
        "{action = 'play', view = 'overlook', return_ticks = -1}",
        "{action = 'play', view = 'overlook', return_ticks = 601}",
        "{action = 'play', view = 'overlook', return_ticks = 0/0}",
        "{action = 'play', view = 'overlook', return_ticks = 1/0}",
    ] {
        let mut vm = script(&format!(
            "return function(tick, actors, _, _, gameplay)
                assert(gameplay.values.score == 3 and actors[1].x == 1)
                if tick == 2 then return {{}} end
                return {{{{11, 9, 0, 0}}}}, {{values = {{score = 4}}, visible = false, camera = {camera}}}
            end"
        ));
        assert!(
            matches!(
                step(&mut vm, 1, false, false, true),
                Err(Error::InvalidBatch(_))
            ),
            "{camera}"
        );
        let (moves, writes) = step(&mut vm, 2, false, false, true).unwrap();
        assert!(moves.is_empty() && writes.values.is_empty());
        assert!(writes.visible.is_none() && writes.camera.is_none());
    }
}

#[test]
fn gameplay_compatibility_wrappers_leave_camera_unavailable() {
    let empty = BTreeMap::new();
    let ui = BTreeMap::new();
    let input = || GameplayInput {
        triggers: &[],
        values: &empty,
        ui: &ui,
        ui_events: &[],
        actions: None,
    };
    let mut vm = script(
        r#"return function(_, _, _, _, gameplay)
            assert(gameplay.camera == nil and gameplay.catalog == nil)
            return {}, {camera = {action = "play", view = "overlook"}}
        end"#,
    );
    assert!(matches!(
        vm.step_with_gameplay(1, &[], 1.0, input()),
        Err(Error::InvalidBatch("camera requests are unavailable"))
    ));

    let catalog = GameplayCatalog::try_from(CatalogDraft {
        items: BTreeMap::from([(
            "lamp".into(),
            CatalogItem {
                name: "Survey Lamp".into(),
                description: String::new(),
            },
        )]),
        ..CatalogDraft::default()
    })
    .unwrap();
    let mut vm = script(
        r#"return function(_, _, _, _, gameplay)
            assert(gameplay.camera == nil and gameplay.catalog.item("lamp").name == "Survey Lamp")
            return {}, {visible = true}
        end"#,
    );
    let (_, writes) = vm
        .step_with_gameplay_catalog(1, &[], 1.0, input(), Some(&catalog))
        .unwrap();
    assert_eq!(writes.visible, Some(true));
    assert!(writes.camera.is_none());
}
