use std::time::Duration;

use zeph_scene::Visual;

use super::*;
use crate::{Entity, EntityTransform, EntityVisual};

mod crowd;

fn point(x: u16, z: u16) -> Cell {
    Cell { x, z }
}

fn entity(id: &str, translation: [f32; 3], scale: [f32; 3]) -> Entity {
    Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        transform: EntityTransform {
            translation,
            scale,
            ..Default::default()
        },
        visual: Some(EntityVisual::Cube),
        components: Default::default(),
    }
}

fn board(second: bool, wall: bool) -> EntityScene {
    let mut scene = EntityScene::new(vec![entity("a", [1.5, 0.3, 1.5], [0.2; 3])]);
    let mut child = entity("a-child", [0.0, 0.5, 0.0], [1.0; 3]);
    child.parent = Some("a".into());
    scene.entities.push(child);
    if second {
        scene.entities.push(entity("b", [5.5, 0.3, 1.5], [0.2; 3]));
    }
    if wall {
        scene
            .entities
            .push(entity("wall", [3.5, 0.5, 3.0], [0.5, 0.5, 3.0]));
    }
    scene.navigation = Some(Box::new(NavigationSettings {
        grid: NavigationGridSettings {
            width: 8,
            height: 6,
            cell_size: 1.0,
            origin: [0.0; 2],
        },
        obstacles: if wall {
            vec!["wall".into()]
        } else {
            Vec::new()
        },
        units: if second {
            vec!["a".into(), "b".into()]
        } else {
            vec!["a".into()]
        },
        speed: 15.0,
        seed: 1,
        crowd_avoidance: false,
        lane: None,
        bake: None,
    }));
    scene
}

fn play(scene: &EntityScene) -> Result<(NavigationScene, Runtime, Vec<EntityId>)> {
    scene.validate()?;
    let mut runtime = Runtime::default();
    let mut handles = HashMap::new();
    let mut ids = Vec::new();
    for (index, entity) in scene.entities.iter().enumerate() {
        let parent = entity.parent.as_ref().map(|_| ids[0]);
        let id = runtime.spawn(parent, entity.transform.local(), None, Some(Visual::Cube))?;
        ids.insert(index, id);
        handles.insert(id, entity.id.clone());
    }
    let nav = NavigationScene::new(
        scene.navigation.as_deref().unwrap(),
        scene,
        &handles,
        &mut runtime,
    )?;
    Ok((nav, runtime, ids))
}

#[test]
fn temporary_blockers_protect_in_flight_units_and_routes_follow_the_baked_surface() -> Result<()> {
    let mut scene = board(false, false);
    scene.terrain = Some(crate::TerrainSettings {
        origin: [0.0; 3],
        cell_size: 1.0,
        width: 9,
        depth: 7,
        heights: (0..63).map(|index| (index % 9) as f32 * 0.1).collect(),
        ..Default::default()
    });
    let mut settings = scene.navigation.take().unwrap();
    settings.bake = Some(NavigationBakeSettings::default());
    settings.bake_terrain(&scene)?;
    scene.navigation = Some(settings);
    let (mut nav, mut runtime, _) = play(&scene)?;
    nav.command(NavigationCommand::SelectAll, &mut runtime)?;
    let goal = point(6, 1);
    let obstruction = point(4, 1);
    order(&mut nav, &mut runtime, goal, false)?;
    nav.step(&mut runtime)?;
    assert!(!nav.snapshot().units[0].route.is_empty());
    assert!(nav.set_cell_blocked(point(1, 1), true).is_err());
    assert!(nav.set_cell_blocked(point(2, 1), true).is_err());
    assert!(nav.snapshot().dynamic_blocked.is_empty());

    nav.set_cell_blocked(obstruction, true)?;
    let blocked = nav.snapshot();
    assert!(blocked.units[0].returning_to_cell);
    assert_eq!(blocked.queued_orders, 0);
    assert_eq!(blocked.dynamic_blocked, [obstruction]);
    nav.step(&mut runtime)?;
    assert!(!nav.snapshot().units[0].returning_to_cell);

    order(&mut nav, &mut runtime, obstruction, false)?;
    assert_eq!(nav.snapshot().rejected_moves, 1);
    order(&mut nav, &mut runtime, goal, false)?;
    let detour = nav.snapshot();
    assert_eq!(detour.accepted_moves, 2);
    assert!(!detour.units[0].route.contains(&obstruction));
    assert!(detour.units[0].route.iter().any(|cell| cell.z != 1));
    for _ in 0..50 {
        nav.step(&mut runtime)?;
        let [x, y, _] = nav.units[0].world_position();
        assert!((y - x * 0.1).abs() < 1e-5);
    }
    assert_eq!(nav.snapshot().units[0].cell, goal);
    nav.set_cell_blocked(obstruction, false)?;
    order(&mut nav, &mut runtime, point(1, 1), false)?;
    assert!(nav.snapshot().units[0].route.contains(&obstruction));
    assert!(play(&scene)?.0.snapshot().dynamic_blocked.is_empty());
    Ok(())
}

fn order(
    nav: &mut NavigationScene,
    runtime: &mut Runtime,
    destination: Cell,
    queued: bool,
) -> Result<()> {
    nav.command(
        NavigationCommand::Move {
            destination,
            queued,
        },
        runtime,
    )
}

fn select(nav: &mut NavigationScene, runtime: &mut Runtime, unit: &str) -> Result<()> {
    nav.command(
        NavigationCommand::Select {
            units: vec![unit.into()],
            additive: false,
        },
        runtime,
    )
}

#[test]
fn navigation_moves_at_fixed_speed_and_consumes_queued_routes() -> Result<()> {
    let authored = board(false, false);
    let (mut nav, mut runtime, ids) = play(&authored)?;
    nav.select_pointer([1.5, 1.5], false, &mut runtime)?;
    nav.move_pointer([3.5, 1.5], false, &mut runtime)?;
    order(&mut nav, &mut runtime, point(3, 2), true)?;
    let queued = nav.snapshot();
    assert_eq!(queued.accepted_moves, 2);
    assert_eq!(queued.units[0].route, [point(2, 1), point(3, 1)]);
    assert_eq!(queued.units[0].pending_orders[0].route, [point(3, 2)]);
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].position, [1.75, 0.3, 1.5]);
    for _ in 1..8 {
        nav.step(&mut runtime)?;
    }
    let junction = nav.snapshot();
    assert_eq!(junction.units[0].position, [3.5, 0.3, 1.5]);
    assert_eq!(junction.units[0].destination, Some(point(3, 2)));
    for _ in 0..4 {
        nav.step(&mut runtime)?;
    }
    let final_state = nav.snapshot();
    assert_eq!(final_state.tick, 12);
    assert_eq!(final_state.units[0].cell, point(3, 2));
    assert_eq!(final_state.queued_orders, 0);
    let expected = [3.5, 0.3, 2.5];
    assert_eq!(final_state.units[0].position, expected);
    runtime.advance_current_pose(Duration::ZERO)?;
    runtime.with_render_world(|world| {
        let instance = world
            .instances()
            .iter()
            .find(|row| row.entity == ids[0])
            .unwrap();
        assert_eq!(instance.transform.w_axis.truncate().to_array(), expected);
    });
    assert_eq!(authored.entities[0].transform.translation, [1.5, 0.3, 1.5]);
    Ok(())
}

#[test]
fn navigation_replace_reverses_an_unfinished_edge_before_turning() -> Result<()> {
    let (mut nav, mut runtime, _) = play(&board(false, true))?;
    nav.command(NavigationCommand::SelectAll, &mut runtime)?;
    order(&mut nav, &mut runtime, point(2, 1), false)?;
    order(&mut nav, &mut runtime, point(2, 4), true)?;
    nav.step(&mut runtime)?;
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].position, [2.0, 0.3, 1.5]);
    order(&mut nav, &mut runtime, point(1, 4), false)?;
    let replaced = nav.snapshot();
    assert_eq!(replaced.units[0].queued_orders, 1);
    assert!(replaced.units[0].returning_to_cell);
    assert_eq!(replaced.units[0].route[0], point(1, 2));
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].position, [1.75, 0.3, 1.5]);
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].position, [1.5, 0.3, 1.5]);
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].position, [1.5, 0.3, 1.75]);
    nav.command(NavigationCommand::Cancel, &mut runtime)?;
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].position, [1.5, 0.3, 1.75]);
    assert_eq!(nav.snapshot().units[0].queued_orders, 0);
    Ok(())
}

#[test]
fn navigation_unreachable_group_order_preserves_all_existing_routes() -> Result<()> {
    let (mut nav, mut runtime, _) = play(&board(true, true))?;
    select(&mut nav, &mut runtime, "a")?;
    order(&mut nav, &mut runtime, point(2, 1), false)?;
    select(&mut nav, &mut runtime, "b")?;
    order(&mut nav, &mut runtime, point(6, 1), false)?;
    nav.command(NavigationCommand::SelectAll, &mut runtime)?;
    let before = nav.snapshot();
    order(&mut nav, &mut runtime, point(1, 3), false)?;
    let rejected = nav.snapshot();
    assert_eq!(rejected.units, before.units);
    assert_eq!(rejected.accepted_moves, before.accepted_moves);
    assert_eq!(rejected.rejected_moves, before.rejected_moves + 1);
    assert_eq!(rejected.path_searches, before.path_searches + 2);
    assert_eq!(rejected.failed_searches, before.failed_searches + 1);
    assert!(rejected.expanded_cells > before.expanded_cells + 1);
    assert!(
        rejected
            .last_move_error
            .unwrap()
            .contains("cannot be reached")
    );
    order(&mut nav, &mut runtime, point(3, 2), true)?;
    nav.move_pointer([8.0, 1.0], false, &mut runtime)?;
    let rejected = nav.snapshot();
    assert_eq!(rejected.units, before.units);
    assert_eq!(rejected.rejected_moves, before.rejected_moves + 3);
    Ok(())
}

#[test]
fn navigation_full_queue_rejects_append_without_a_partial_group_order() -> Result<()> {
    let (mut nav, mut runtime, _) = play(&board(true, false))?;
    select(&mut nav, &mut runtime, "a")?;
    for i in 0..QUEUE_LIMIT {
        order(
            &mut nav,
            &mut runtime,
            point(if i % 2 == 0 { 2 } else { 1 }, 1),
            true,
        )?;
    }
    nav.command(NavigationCommand::SelectAll, &mut runtime)?;
    let before = nav.snapshot();
    order(&mut nav, &mut runtime, point(0, 4), true)?;
    let after = nav.snapshot();
    assert_eq!(after.units, before.units);
    assert_eq!(after.queued_orders, QUEUE_LIMIT);
    assert_eq!(after.rejected_moves, 1);
    assert!(after.last_move_error.unwrap().contains("full order queue"));
    Ok(())
}

#[test]
fn navigation_retirement_clears_orders_and_hides_subtree_until_restored() -> Result<()> {
    let (mut nav, mut runtime, ids) = play(&board(false, false))?;
    nav.command(NavigationCommand::SelectAll, &mut runtime)?;
    order(&mut nav, &mut runtime, point(4, 1), false)?;
    nav.step(&mut runtime)?;
    let previous = nav.snapshot().units[0].position;
    nav.command(
        NavigationCommand::SetUnitEnabled {
            unit: "a".into(),
            enabled: false,
        },
        &mut runtime,
    )?;
    nav.step(&mut runtime)?;
    nav.select_pointer([previous[0], previous[2]], false, &mut runtime)?;
    runtime.advance_current_pose(Duration::ZERO)?;
    runtime.with_render_world(|world| assert!(world.instances().is_empty()));
    let retired = nav.snapshot();
    assert_eq!(
        (retired.active, retired.selected, retired.queued_orders),
        (0, 0, 0)
    );
    assert_eq!(retired.units[0].position, previous);

    nav.command(
        NavigationCommand::SetUnitEnabled {
            unit: "a".into(),
            enabled: true,
        },
        &mut runtime,
    )?;
    nav.step(&mut runtime)?;
    runtime.advance_current_pose(Duration::ZERO)?;
    runtime.with_render_world(|world| {
        let visible: Vec<_> = world.instances().iter().map(|item| item.entity).collect();
        assert_eq!(visible, ids);
    });
    let restored = nav.snapshot();
    assert_eq!(
        (restored.active, restored.selected, restored.queued_orders),
        (1, 0, 0)
    );
    assert_eq!(restored.units[0].position, previous);
    Ok(())
}

#[test]
fn navigation_settings_round_trip_and_reject_bad_roles_and_grid() -> Result<()> {
    let scene = board(true, true);
    scene.validate()?;
    let serialized = serde_json::to_string(&scene)?;
    let restored: EntityScene = serde_json::from_str(&serialized)?;
    assert_eq!(restored, scene);
    let mut invalid = restored.clone();
    invalid
        .navigation
        .as_mut()
        .unwrap()
        .units
        .push("wall".into());
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("duplicate navigation role")
    );
    let mut invalid = restored.clone();
    invalid.entities[3].transform.rotation_degrees[1] = 45.0;
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("unrotated cube")
    );
    let mut invalid = restored.clone();
    invalid.entities[0].transform.translation[0] = 3.5;
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("blocked cell")
    );
    let mut invalid = restored.clone();
    invalid.navigation.as_mut().unwrap().units[0] = "a-child".into();
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("must be a root")
    );
    let mut invalid = restored;
    invalid.navigation.as_mut().unwrap().grid.width = 129;
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("invalid navigation grid")
    );
    Ok(())
}

#[test]
fn navigation_large_roster_reuses_plans_and_repeats_seeded_assignments() -> Result<()> {
    let units: Vec<_> = (0..96)
        .map(|index| {
            entity(
                &format!("unit-{index}"),
                [(index % 24) as f32 + 0.5, 0.3, (index / 24) as f32 + 0.5],
                [0.2; 3],
            )
        })
        .collect();
    let ids = units.iter().map(|unit| unit.id.clone()).collect();
    let mut scene = EntityScene::new(units);
    scene.navigation = Some(Box::new(NavigationSettings {
        grid: NavigationGridSettings {
            width: 24,
            height: 24,
            cell_size: 1.0,
            origin: [0.0; 2],
        },
        obstacles: Vec::new(),
        units: ids,
        speed: 15.0,
        seed: 7,
        crowd_avoidance: false,
        lane: None,
        bake: None,
    }));
    let probe = |scene: &EntityScene| -> Result<_> {
        let (mut nav, mut runtime, _) = play(scene)?;
        nav.command(NavigationCommand::SelectAll, &mut runtime)?;
        order(&mut nav, &mut runtime, point(12, 12), false)?;
        let first = nav.snapshot();
        order(&mut nav, &mut runtime, point(12, 12), false)?;
        let repeated = nav.snapshot();
        assert_eq!(
            (first.selected, first.active, first.queued_orders),
            (96, 96, 96)
        );
        assert_eq!(first.path_searches, 96);
        assert_eq!(repeated.path_searches, 192);
        assert_eq!(repeated.retained_bytes, first.retained_bytes);
        assert_eq!(repeated.units, first.units);
        let slots: std::collections::HashSet<_> =
            first.units.iter().map(|unit| unit.destination).collect();
        assert_eq!(slots.len(), 96);
        Ok(first.units)
    };
    let first = probe(&scene)?;
    assert_eq!(probe(&scene)?, first);
    scene.navigation.as_mut().unwrap().seed = 8;
    assert_ne!(probe(&scene)?, first);
    Ok(())
}
