use super::{board, entity, order, play, point, select};
use crate::{NavigationBakeSettings, NavigationCommand, NavigationSnapshot, TerrainSettings};
use anyhow::Result;
use zeph_gameplay::{
    ability::{AbilityConfig, Targeting},
    lane::{LanePhase, LaneSettings, LaneUnitSettings},
};

fn lane_board(objective_health: u16, radius: f32) -> crate::EntityScene {
    let mut scene = board(false, false);
    scene.entities = vec![
        entity("hero", [2.5, 0.3, 1.5], [0.2; 3]),
        entity("core", [6.5, 0.3, 3.5], [0.2; 3]),
        entity("ally", [3.5, 0.3, 1.5], [0.2; 3]),
        entity("enemy", [5.5, 0.3, 1.5], [0.2; 3]),
    ];
    let settings = scene.navigation.as_mut().unwrap();
    settings.crowd_avoidance = true;
    settings.speed = 30.0;
    settings.units = scene.entities.iter().map(|unit| unit.id.clone()).collect();
    settings.lane = Some(Box::new(LaneSettings {
        hero: "hero".into(),
        hero_health: 100,
        ability: AbilityConfig {
            targeting: Targeting::Burst { radius },
            damage: 20,
            cooldown_ticks: 2,
        },
        energy: 10,
        ability_cost: 1,
        energy_regen_ticks: 12,
        vision_cells: 6,
        objective: "core".into(),
        objective_health,
        wave_interval_ticks: 3,
        attack_range_cells: 1,
        attack_damage: 1,
        attack_cooldown_ticks: 4,
        unit_health: 10,
        allies: vec![LaneUnitSettings {
            unit: "ally".into(),
            goal: point(3, 3),
        }],
        enemies: vec![LaneUnitSettings {
            unit: "enemy".into(),
            goal: point(1, 1),
        }],
    }));
    scene
}

#[test]
fn crowd_lane_defers_an_incoming_spawn_releases_a_killed_unit_and_retries() -> Result<()> {
    let scene = lane_board(100, 2.3);
    let (mut nav, mut runtime, _) = play(&scene)?;
    let initial = nav.snapshot();
    assert_eq!(initial.active, 2);
    order(&mut nav, &mut runtime, point(3, 1), false)?;
    nav.step_lane(&mut runtime, false, false)?;
    let delayed = nav.snapshot();
    assert_eq!(delayed.units[0].reserved_cell, Some(point(3, 1)));
    assert!(!delayed.units[2].enabled && delayed.units[3].enabled);
    assert_eq!(delayed.lane.as_ref().unwrap().deferred_spawns, 1);
    separated(&delayed);

    nav.step_lane(&mut runtime, false, true)?;
    let hit = nav.snapshot();
    assert_eq!(hit.lane.as_ref().unwrap().summary.hits, 1);
    assert!(!hit.units[3].enabled);
    assert_eq!(hit.units[3].position[0], 5.0);
    assert_eq!(hit.units[3].queued_orders, 0);
    assert_eq!(hit.units[3].reserved_cell, None);
    let claims = nav.crowd.as_ref().unwrap();
    assert!(!claims.is_claimed(point(4, 1)) && !claims.is_claimed(point(5, 1)));
    separated(&hit);

    order(&mut nav, &mut runtime, point(2, 1), false)?;
    nav.step_lane(&mut runtime, false, false)?;
    nav.step_lane(&mut runtime, false, false)?;
    let returned = nav.snapshot();
    assert_eq!(returned.lane.as_ref().unwrap().summary.waves, 2);
    assert_eq!(returned.active, 4);
    assert_eq!(
        (returned.units[2].cell, returned.units[3].cell),
        (point(3, 1), point(5, 1))
    );
    separated(&returned);
    Ok(())
}

#[test]
fn crowd_lane_freezes_live_edges_on_victory_and_resets_claims_on_restart() -> Result<()> {
    let scene = lane_board(20, 6.0);
    let (mut nav, mut runtime, _) = play(&scene)?;
    let initial = nav.snapshot();
    nav.step_lane(&mut runtime, false, false)?;
    nav.step_lane(&mut runtime, false, true)?;
    let won = nav.snapshot();
    assert_eq!(won.lane.as_ref().unwrap().summary.phase, LanePhase::Won);
    assert_eq!(won.units[2].reserved_cell, Some(point(3, 2)));
    assert_eq!(won.queued_orders, 0);
    nav.step_lane(&mut runtime, false, false)?;
    assert_eq!(nav.snapshot().units, won.units);
    nav.step_lane(&mut runtime, true, false)?;
    let restarted = nav.snapshot();
    assert_eq!(restarted.units, initial.units);
    assert_eq!(restarted.lane, initial.lane);
    assert_eq!(restarted.crowd, initial.crowd);
    assert!(!nav.crowd.as_ref().unwrap().is_claimed(point(3, 2)));
    Ok(())
}

fn separated(snapshot: &NavigationSnapshot) {
    let active: Vec<_> = snapshot.units.iter().filter(|unit| unit.enabled).collect();
    for (index, a) in active.iter().enumerate() {
        for b in &active[index + 1..] {
            assert_ne!(a.cell, b.cell);
            assert!(
                !a.reserved_cell
                    .is_some_and(|cell| cell == b.cell || Some(cell) == b.reserved_cell)
            );
            assert_ne!(b.reserved_cell, Some(a.cell));
            let dx = a.position[0] - b.position[0];
            let dz = a.position[2] - b.position[2];
            assert!(dx.hypot(dz) >= 0.99999, "{a:?} {b:?}");
        }
    }
}

#[test]
fn crowd_retreats_to_a_distant_bay_for_delayed_opposing_orders() -> Result<()> {
    let mut scene = board(true, false);
    let settings = scene.navigation.as_mut().unwrap();
    settings.crowd_avoidance = true;
    settings.grid.height = 3;
    for (id, x, z, half_width) in [
        ("north", 4.0, 0.5, 3.99),
        ("south-left", 1.5, 2.5, 1.49),
        ("south-right", 6.0, 2.5, 1.99),
    ] {
        scene
            .entities
            .push(entity(id, [x, 0.25, z], [half_width, 0.25, 0.49]));
        settings.obstacles.push(id.into());
    }
    let replay = || -> Result<_> {
        let (mut nav, mut runtime, _) = play(&scene)?;
        select(&mut nav, &mut runtime, "a")?;
        order(&mut nav, &mut runtime, point(5, 1), false)?;
        order(&mut nav, &mut runtime, point(6, 1), true)?;
        for _ in 0..28 {
            nav.step(&mut runtime)?;
            separated(&nav.snapshot());
        }
        assert_eq!(nav.snapshot().units[0].cell, point(4, 1));
        select(&mut nav, &mut runtime, "b")?;
        order(&mut nav, &mut runtime, point(1, 1), false)?;
        let mut pocket = false;
        for _ in 0..160 {
            nav.step(&mut runtime)?;
            let frame = nav.snapshot();
            separated(&frame);
            pocket |= frame.units.iter().any(|unit| unit.cell == point(3, 2));
        }
        let end = nav.snapshot();
        let crowd = end.crowd.as_ref().unwrap();
        assert!(
            pocket && crowd.yields > 0 && crowd.wait_ticks > 0,
            "{end:?}"
        );
        assert_eq!(end.units[0].cell, point(6, 1), "{end:?}");
        assert_eq!(end.units[1].cell, point(1, 1), "{end:?}");
        assert_eq!(end.queued_orders, 0);
        Ok(end)
    };
    assert_eq!(replay()?, replay()?);
    Ok(())
}

#[test]
fn crowd_reroutes_around_a_stationary_unit_and_keeps_queued_destinations() -> Result<()> {
    let mut scene = board(true, false);
    scene.navigation.as_mut().unwrap().crowd_avoidance = true;
    let (mut nav, mut runtime, _) = play(&scene)?;
    select(&mut nav, &mut runtime, "a")?;
    order(&mut nav, &mut runtime, point(5, 1), false)?;
    for _ in 0..28 {
        nav.step(&mut runtime)?;
    }
    let waiting = nav.snapshot();
    assert_eq!(waiting.units[0].cell, point(4, 1));
    assert!(waiting.units[0].crowd_waiting);
    assert_eq!(waiting.crowd.unwrap().searches, 0);
    order(&mut nav, &mut runtime, point(7, 1), false)?;
    order(&mut nav, &mut runtime, point(7, 2), true)?;
    for _ in 0..80 {
        nav.step(&mut runtime)?;
        separated(&nav.snapshot());
    }
    let end = nav.snapshot();
    assert!(end.crowd.as_ref().unwrap().reroutes > 0);
    assert_eq!(end.units[0].cell, point(7, 2));
    assert_eq!(end.units[1].cell, point(5, 1));
    assert_eq!(end.queued_orders, 0);
    Ok(())
}

#[test]
fn crowd_keeps_baked_blockers_out_of_a_returning_edge() -> Result<()> {
    let mut scene = board(false, false);
    scene.terrain = Some(TerrainSettings {
        origin: [0.0; 3],
        cell_size: 1.0,
        width: 9,
        depth: 7,
        heights: vec![0.0; 63],
        ..Default::default()
    });
    let mut settings = scene.navigation.take().unwrap();
    settings.crowd_avoidance = true;
    settings.bake = Some(NavigationBakeSettings::default());
    settings.bake_terrain(&scene)?;
    scene.navigation = Some(settings);
    let (mut nav, mut runtime, _) = play(&scene)?;
    select(&mut nav, &mut runtime, "a")?;
    order(&mut nav, &mut runtime, point(6, 1), false)?;
    nav.step(&mut runtime)?;
    nav.command(NavigationCommand::Cancel, &mut runtime)?;
    let next = point(2, 1);
    assert_eq!(nav.snapshot().units[0].reserved_cell, Some(next));
    assert!(nav.set_cell_blocked(next, true).is_err());
    nav.step(&mut runtime)?;
    nav.set_cell_blocked(next, true)?;
    assert_eq!(nav.snapshot().dynamic_blocked, [next]);
    Ok(())
}

#[test]
fn crowd_waits_in_a_full_corridor_and_releases_disabled_claims() -> Result<()> {
    let mut scene = board(true, false);
    let settings = scene.navigation.as_mut().unwrap();
    settings.crowd_avoidance = true;
    settings.grid.width = 2;
    settings.grid.height = 1;
    scene.entities[0].transform.translation = [0.5, 0.3, 0.5];
    scene.entities[2].transform.translation = [1.5, 0.3, 0.5];
    let (mut nav, mut runtime, _) = play(&scene)?;
    select(&mut nav, &mut runtime, "a")?;
    order(&mut nav, &mut runtime, point(1, 0), false)?;
    select(&mut nav, &mut runtime, "b")?;
    order(&mut nav, &mut runtime, point(0, 0), false)?;
    for _ in 0..36 {
        nav.step(&mut runtime)?;
        separated(&nav.snapshot());
    }
    let blocked = nav.snapshot();
    let crowd = blocked.crowd.unwrap();
    assert_eq!(crowd.waiting_units, 2);
    assert_eq!(crowd.searches, 6);
    let activation = |enabled| NavigationCommand::SetUnitEnabled {
        unit: "b".into(),
        enabled,
    };
    nav.command(activation(false), &mut runtime)?;
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].reserved_cell, Some(point(1, 0)));
    let reserved = nav.snapshot();
    assert!(nav.command(activation(true), &mut runtime).is_err());
    assert_eq!(reserved, nav.snapshot());
    select(&mut nav, &mut runtime, "a")?;
    nav.command(NavigationCommand::Cancel, &mut runtime)?;
    assert_eq!(nav.snapshot().units[0].reserved_cell, Some(point(1, 0)));
    nav.step(&mut runtime)?;
    assert_eq!(nav.snapshot().units[0].reserved_cell, None);
    nav.command(activation(true), &mut runtime)?;
    separated(&nav.snapshot());
    Ok(())
}
