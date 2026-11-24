use super::*;
use crate::ability::Targeting;

const IDS: [&str; 4] = ["enemy", "objective", "hero", "ally"];
const ENEMY: usize = 0;
const OBJECTIVE: usize = 1;
const HERO: usize = 2;
const ALLY: usize = 3;

fn cell(x: u16, z: u16) -> Cell {
    Cell { x, z }
}

fn pose(x: f32, z: f32) -> LanePosition {
    LanePosition {
        point: [x, z],
        cell: cell(x.floor() as u16, z.floor() as u16),
    }
}

fn center(x: u16, z: u16) -> LanePosition {
    pose(f32::from(x) + 0.5, f32::from(z) + 0.5)
}

fn unit(id: &str, goal: Cell) -> LaneUnitSettings {
    LaneUnitSettings {
        unit: id.to_owned(),
        goal,
    }
}

fn settings() -> LaneSettings {
    LaneSettings {
        hero: "hero".to_owned(),
        hero_health: 20,
        ability: AbilityConfig {
            targeting: Targeting::Burst { radius: 6.0 },
            damage: 10,
            cooldown_ticks: 2,
        },
        energy: 4,
        ability_cost: 2,
        energy_regen_ticks: 5,
        vision_cells: 3,
        objective: "objective".to_owned(),
        objective_health: 20,
        wave_interval_ticks: 4,
        attack_range_cells: 1,
        attack_damage: 5,
        attack_cooldown_ticks: 2,
        unit_health: 10,
        allies: vec![unit("ally", cell(6, 4))],
        enemies: vec![unit("enemy", cell(2, 4))],
    }
}

fn open_grid() -> Grid {
    Grid::new(9, 7, []).unwrap()
}

fn spread_out() -> [LanePosition; 4] {
    [center(8, 6), center(8, 0), center(0, 0), center(0, 6)]
}

#[test]
fn blocked_wave_slots_stay_inactive_until_a_later_boundary() -> Result<(), LaneError> {
    let grid = open_grid();
    let mut battle = LaneBattle::new(&settings(), &IDS, &grid, 1.0)?;
    let poses = spread_out();
    battle.step_with_spawn_gate(&grid, &poses, false, |_| false)?;
    assert_eq!(battle.snapshot().deferred_spawns, 2);
    assert_eq!(battle.summary().waves, 0);
    assert!(battle.events().is_empty());
    assert!(!battle.alive(ALLY) && !battle.alive(ENEMY));

    for _ in 0..3 {
        battle.step(&grid, &poses, false)?;
    }
    assert!(!battle.alive(ALLY) && !battle.alive(ENEMY));
    battle.step_with_spawn_gate(&grid, &poses, false, |index| index == ALLY)?;
    assert_eq!(battle.snapshot().deferred_spawns, 3);
    assert_eq!(battle.summary().waves, 1);
    assert!(battle.alive(ALLY) && !battle.alive(ENEMY));

    for _ in 0..4 {
        battle.step(&grid, &poses, false)?;
    }
    assert_eq!(battle.summary().waves, 2);
    assert!(battle.alive(ALLY) && battle.alive(ENEMY));
    battle.reset();
    assert_eq!(battle.snapshot().deferred_spawns, 0);
    Ok(())
}

#[test]
fn authored_roles_partition_the_roster_and_configure_open_goals() -> Result<(), LaneError> {
    let grid = Grid::new(9, 7, [cell(4, 3)]).unwrap();
    let original = settings();
    original.validate(&IDS, &grid, 1.0)?;
    assert_eq!(LaneBattle::new(&original, &IDS, &grid, 1.0)?.hero(), HERO);
    assert_eq!(
        original.validate(&["hero", "enemy", "ally", "objective", "extra"], &grid, 1.0),
        Err(LaneError::UnassignedUnit("extra".to_owned()))
    );
    assert_eq!(
        original.validate(&["hero", "enemy", "ally"], &grid, 1.0),
        Err(LaneError::UnknownUnit("objective".to_owned()))
    );
    assert_eq!(
        original.validate(&["hero", "enemy", "ally", "ally"], &grid, 1.0),
        Err(LaneError::DuplicateUnit("ally".to_owned()))
    );

    let mut invalid = original.clone();
    invalid.allies[0].unit = "hero".to_owned();
    assert_eq!(
        invalid.validate(&IDS, &grid, 1.0),
        Err(LaneError::DuplicateUnit("hero".to_owned()))
    );
    for goal in [cell(4, 3), cell(9, 3)] {
        let mut invalid = original.clone();
        invalid.allies[0].goal = goal;
        assert_eq!(
            invalid.validate(&IDS, &grid, 1.0),
            Err(LaneError::InvalidGoal {
                unit: "ally".to_owned(),
                goal
            })
        );
    }
    Ok(())
}

#[test]
fn invalid_resources_and_ability_extents_are_rejected() {
    let grid = open_grid();
    let mut invalid = settings();
    invalid.ability_cost = invalid.energy + 1;
    assert_eq!(
        invalid.validate(&IDS, &grid, 1.0),
        Err(LaneError::Setting("ability_cost"))
    );
    invalid.ability_cost = invalid.energy;
    invalid.energy_regen_ticks = 0;
    assert_eq!(
        invalid.validate(&IDS, &grid, 1.0),
        Err(LaneError::Setting("energy_regen_ticks"))
    );
    invalid.energy_regen_ticks = 5;
    invalid.ability.targeting = Targeting::Ray { range: 1.0 };
    assert_eq!(
        invalid.validate(&IDS, &grid, 1.0),
        Err(LaneError::Setting("ability targeting"))
    );
    invalid.ability.targeting = Targeting::Burst { radius: 16.25 };
    assert_eq!(
        invalid.validate(&IDS, &grid, 1.0),
        Err(LaneError::Setting("ability targeting"))
    );
    assert_eq!(invalid.validate(&IDS, &grid, 2.0), Ok(()));
}

#[test]
fn bad_step_input_preserves_authoritative_state_and_pending_events() -> Result<(), LaneError> {
    let grid = open_grid();
    let mut battle = LaneBattle::new(&settings(), &IDS, &grid, 1.0)?;
    let mut poses = spread_out();
    battle.step(&grid, &poses, false)?;
    let prior = battle.snapshot();
    let events = battle.events().to_vec();
    let reshaped = Grid::new(7, 9, []).unwrap();
    assert_eq!(
        battle.step(&reshaped, &poses, true),
        Err(LaneError::GridDimensions)
    );
    assert_eq!(
        battle.step(&grid, &poses[..3], true),
        Err(LaneError::PoseCount {
            expected: 4,
            actual: 3
        })
    );
    poses[HERO].point[0] = f32::NAN;
    assert_eq!(
        battle.step(&grid, &poses, true),
        Err(LaneError::InvalidPosition(HERO))
    );
    poses[HERO] = center(2, 2);
    let blocked = Grid::new(9, 7, [poses[HERO].cell]).unwrap();
    assert_eq!(
        battle.step(&blocked, &poses, true),
        Err(LaneError::InvalidPosition(HERO))
    );
    assert_eq!(battle.snapshot(), prior);
    assert_eq!(battle.events(), events);
    Ok(())
}

#[test]
fn burst_uses_authoritative_visibility_as_a_target_filter() -> Result<(), LaneError> {
    let grid = Grid::new(9, 7, [cell(3, 2)]).unwrap();
    let mut settings = settings();
    settings.ability.cooldown_ticks = 1;
    let mut battle = LaneBattle::new(&settings, &IDS, &grid, 1.0)?;
    let mut poses = [center(4, 2), pose(7.6, 2.5), center(2, 2), center(2, 3)];
    assert!(battle.alive(OBJECTIVE));
    assert!(battle.visible(HERO));
    assert!(!battle.visible(OBJECTIVE));
    assert!(!battle.alive(ENEMY));

    battle.step(&grid, &poses, true)?;
    assert!(battle.alive(ENEMY) && !battle.visible(ENEMY));
    assert!(battle.visible(ALLY));
    assert_eq!((battle.summary().casts, battle.summary().hits), (1, 0));

    poses[HERO] = pose(4.1, 3.8);
    battle.step(&grid, &poses, false)?;
    assert!(battle.visible(ENEMY));
    assert!(!battle.visible(OBJECTIVE));
    battle.step(&grid, &poses, true)?;
    let after = battle.snapshot();
    assert_eq!((after.summary.casts, after.summary.hits), (2, 1));
    assert_eq!(after.actors[ALLY].health, settings.unit_health);
    assert_eq!(after.actors[OBJECTIVE].health, settings.objective_health);
    assert!(!battle.alive(ENEMY) && !battle.visible(ENEMY));
    assert_eq!(battle.events(), [LaneEvent::Retire { index: ENEMY }]);

    poses[HERO] = pose(5.2, 3.5);
    battle.step(&grid, &poses, true)?;
    assert!(battle.visible(OBJECTIVE));
    assert_eq!(battle.summary().casts, 2);
    battle.reset();
    assert!(!battle.visible(OBJECTIVE));
    assert!(battle.alive(OBJECTIVE) && battle.visible(HERO));
    assert!(battle.events().is_empty());
    Ok(())
}

#[test]
fn energy_and_cooldown_gate_casts_at_their_exact_boundary_ticks() -> Result<(), LaneError> {
    let grid = open_grid();
    let mut battle = LaneBattle::new(&settings(), &IDS, &grid, 1.0)?;
    let poses = spread_out();
    let expected = [
        (1, 2, 2, false),
        (1, 2, 1, false),
        (2, 0, 2, false),
        (2, 0, 1, false),
        (2, 1, 0, false),
        (2, 1, 0, false),
        (2, 1, 0, false),
        (2, 1, 0, false),
        (2, 1, 0, false),
        (3, 0, 2, false),
    ];
    for (tick, expected) in expected.into_iter().enumerate() {
        battle.step(&grid, &poses, true)?;
        let state = battle.summary();
        assert_eq!(state.tick, tick as u64 + 1);
        assert_eq!(
            (
                state.casts,
                state.energy,
                state.cooldown_remaining,
                state.ability_ready
            ),
            expected
        );
    }
    assert_eq!(battle.summary().hits, 0);
    for _ in 0..25 {
        battle.step(&grid, &poses, false)?;
    }
    assert_eq!(battle.summary().energy, settings().energy);
    assert!(battle.summary().ability_ready);
    Ok(())
}

#[test]
fn traveling_wave_units_trade_attacks_and_respawn_only_at_a_later_wave() -> Result<(), LaneError> {
    let grid = open_grid();
    let mut settings = settings();
    settings.wave_interval_ticks = 2;
    let mut battle = LaneBattle::new(&settings, &IDS, &grid, 1.0)?;
    let poses = [pose(4.7, 3.5), center(8, 0), center(0, 0), pose(3.9, 3.5)];
    battle.step(&grid, &poses, false)?;
    let spawns = [
        LaneEvent::Spawn {
            index: ENEMY,
            goal: settings.enemies[0].goal,
        },
        LaneEvent::Spawn {
            index: ALLY,
            goal: settings.allies[0].goal,
        },
    ];
    assert_eq!(battle.events(), spawns);
    assert_eq!(battle.snapshot().attacks, 2);
    assert_eq!(battle.snapshot().actors[ENEMY].health, 5);
    assert_eq!(battle.snapshot().actors[ALLY].health, 5);
    assert!(!battle.visible(ENEMY));

    let mut moved = poses;
    moved[ALLY] = pose(4.1, 3.5);
    moved[ENEMY] = pose(4.9, 3.5);
    battle.step(&grid, &moved, false)?;
    assert!(battle.events().is_empty());
    assert_eq!(battle.snapshot().attacks, 2);
    battle.step(&grid, &moved, false)?;
    assert_eq!(
        battle.events(),
        [
            LaneEvent::Retire { index: ENEMY },
            LaneEvent::Retire { index: ALLY }
        ]
    );
    assert_eq!(battle.snapshot().attacks, 4);
    assert_eq!(battle.summary().waves, 1);

    battle.step(&grid, &poses, false)?;
    assert!(!battle.alive(ALLY) && !battle.alive(ENEMY));
    battle.step(&grid, &poses, false)?;
    assert_eq!(battle.events(), spawns);
    assert_eq!(battle.summary().waves, 2);
    assert_eq!(battle.snapshot().attacks, 6);
    Ok(())
}

#[test]
fn attacks_use_obstacle_los_and_resolve_world_distance_ties_by_roster() -> Result<(), LaneError> {
    let grid = Grid::new(9, 7, [cell(3, 2)]).unwrap();
    assert!(!line_clear(&grid, cell(2, 2), cell(3, 3)));
    assert!(!line_clear(&grid, cell(3, 3), cell(2, 2)));
    assert!(line_clear(&grid, cell(2, 2), cell(2, 4)));
    let mut settings = settings();
    settings.attack_range_cells = 2;
    let mut battle = LaneBattle::new(&settings, &IDS, &grid, 1.0)?;
    let poses = [center(3, 3), center(8, 0), center(2, 2), center(0, 4)];
    battle.step(&grid, &poses, false)?;
    assert_eq!(battle.snapshot().attacks, 0);
    assert!(!battle.visible(ENEMY));

    battle.reset();
    let poses = [center(4, 4), center(8, 0), pose(4.5, 5.25), pose(4.5, 3.75)];
    battle.step(&grid, &poses, false)?;
    assert_eq!(battle.snapshot().attacks, 2);
    assert_eq!(
        battle.summary().hero_health,
        settings.hero_health - settings.attack_damage
    );
    assert_eq!(battle.snapshot().actors[ALLY].health, settings.unit_health);

    battle.reset();
    let poses = [
        pose(4.95, 4.2),
        center(8, 0),
        pose(3.05, 4.2),
        pose(5.1, 4.2),
    ];
    battle.step(&grid, &poses, false)?;
    assert_eq!(battle.summary().hero_health, settings.hero_health);
    assert_eq!(
        battle.snapshot().actors[ALLY].health,
        settings.unit_health - settings.attack_damage
    );
    Ok(())
}

#[test]
fn hero_death_wins_the_tie_and_the_round_freezes_until_reset() -> Result<(), LaneError> {
    let grid = open_grid();
    let mut settings = settings();
    settings.hero_health = settings.attack_damage;
    settings.objective_health = settings.ability.damage;
    let mut battle = LaneBattle::new(&settings, &IDS, &grid, 1.0)?;
    let poses = [center(3, 2), center(5, 2), center(4, 2), center(0, 6)];
    battle.step(&grid, &poses, true)?;
    let tied = battle.snapshot();
    assert_eq!(
        (
            tied.summary.phase,
            tied.summary.hero_health,
            tied.summary.objective_health
        ),
        (LanePhase::Lost, 0, 0)
    );
    assert_eq!(tied.summary.hits, 2);
    assert_eq!(tied.attacks, 1);
    assert_eq!(
        &battle.events()[2..],
        [
            LaneEvent::Retire { index: ENEMY },
            LaneEvent::Retire { index: OBJECTIVE },
            LaneEvent::Retire { index: HERO }
        ]
    );
    battle.step(&grid, &poses, true)?;
    assert_eq!(battle.snapshot(), tied);
    assert!(battle.events().is_empty());

    battle.reset();
    let poses = [center(0, 0), center(5, 2), center(4, 2), center(0, 6)];
    battle.step(&grid, &poses, true)?;
    assert_eq!(battle.summary().phase, LanePhase::Won);
    assert!(!battle.summary().ability_ready);
    assert_eq!(battle.summary().hero_health, settings.hero_health);
    assert_eq!(
        battle.events().last(),
        Some(&LaneEvent::Retire { index: OBJECTIVE })
    );
    Ok(())
}

#[test]
fn simultaneous_96_unit_spawns_reuse_buffers_and_repeat_after_reset() -> Result<(), LaneError> {
    let grid = Grid::new(24, 12, []).unwrap();
    let mut settings = settings();
    settings.unit_health = 1;
    settings.allies.clear();
    settings.enemies.clear();
    let mut poses = vec![center(0, 11), center(23, 11)];
    let mut ids = vec![settings.hero.clone(), settings.objective.clone()];
    for pair in 0..48 {
        let x = 3 * (pair % 8);
        let z = 2 * (pair / 8);
        let ally = format!("ally-{pair}");
        let enemy = format!("enemy-{pair}");
        settings.allies.push(unit(&ally, cell(x + 1, z)));
        settings.enemies.push(unit(&enemy, cell(x, z)));
        ids.extend([ally, enemy]);
        poses.extend([center(x, z), center(x + 1, z)]);
    }
    let ids = ids.iter().map(String::as_str).collect::<Vec<_>>();
    let mut battle = LaneBattle::new(&settings, &ids, &grid, 1.0)?;
    let initial = battle.snapshot();
    let mut run = || -> Result<_, LaneError> {
        for offset in 0..500 {
            battle.step(&grid, &poses, offset % 7 == 0)?;
            assert_eq!(battle.retained_bytes(), initial.retained_bytes);
            if offset % 4 == 0 {
                assert_eq!(battle.events().len(), 192);
                for (pair, (&spawn, &retire)) in battle.events()[..96]
                    .iter()
                    .zip(&battle.events()[96..])
                    .enumerate()
                {
                    assert!(matches!(spawn, LaneEvent::Spawn { index, .. } if index == pair + 2));
                    assert_eq!(retire, LaneEvent::Retire { index: pair + 2 });
                }
            } else {
                assert!(battle.events().is_empty());
            }
        }
        let result = battle.snapshot();
        assert_eq!(result.summary.waves, 125);
        assert_eq!(result.attacks, 12_000);
        battle.reset();
        assert_eq!(battle.snapshot(), initial);
        Ok(result)
    };
    assert_eq!(run()?, run()?);
    Ok(())
}
