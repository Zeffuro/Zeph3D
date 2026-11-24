use super::*;

const IDLE: DuelInput = DuelInput {
    left: false,
    right: false,
    attack_pressed: false,
};
const ATTACK: DuelInput = DuelInput {
    attack_pressed: true,
    ..IDLE
};
const LEFT: DuelInput = DuelInput { left: true, ..IDLE };
const RIGHT: DuelInput = DuelInput {
    right: true,
    ..IDLE
};

fn rules() -> DuelRules {
    DuelRules {
        max_health: 100,
        arena_half_width: 100,
        spawn_distance: 12,
        walk_speed: 4,
        push_half_width: 4,
        hurtbox: DuelBox {
            x: 0,
            y: 6,
            half_width: 4,
            half_height: 6,
        },
        input_buffer_ticks: 5,
        round_ticks: 300,
        strike: DuelStrike {
            startup: 2,
            active: 3,
            recovery: 2,
            hitstop: 2,
            hitstun: 3,
            damage: 25,
            hitbox: DuelBox {
                x: 17,
                y: 6,
                half_width: 6,
                half_height: 2,
            },
        },
    }
}

fn frame(duel: &Duel, player: usize) -> Option<u16> {
    duel.fighter(player).attack.map(|attack| attack.frame)
}

#[test]
fn timeline_has_exact_frames_and_one_hit_with_frozen_motion() -> Result<(), DuelError> {
    let mut duel = Duel::new(rules())?;
    duel.step([ATTACK, IDLE], false)?;
    assert_eq!(frame(&duel, 0), Some(0));
    assert_eq!(duel.boxes(0).hit, None);
    duel.step([IDLE; 2], false)?;
    assert_eq!(frame(&duel, 0), Some(1));
    assert_eq!(duel.boxes(0).hit, None);
    assert_eq!(duel.fighter(1).health, 100);
    duel.step([IDLE; 2], false)?;
    assert_eq!(duel.boxes(0).hit.unwrap().x, 5);
    assert_eq!(frame(&duel, 0), Some(2));
    assert!(duel.fighter(0).attack.unwrap().connected);
    assert_eq!(duel.fighter(1).health, 75);
    assert_eq!(duel.hitstop(), 2);
    assert_eq!(duel.round_tick(), 3);

    for remaining in [1, 0] {
        duel.step([LEFT, RIGHT], false)?;
        assert_eq!(duel.hitstop(), remaining);
        assert_eq!(duel.round_tick(), 3);
        assert_eq!(frame(&duel, 0), Some(2));
        assert_eq!(duel.fighter(1).hitstun, 3);
        assert_eq!(duel.fighter(1).x, 12);
    }

    for (attack_frame, remaining) in [(3, 2), (4, 1), (5, 0)] {
        duel.step([LEFT, RIGHT], false)?;
        assert_eq!(frame(&duel, 0), Some(attack_frame));
        assert_eq!(duel.boxes(0).hit.is_some(), attack_frame < 5);
        assert_eq!(duel.fighter(1).hitstun, remaining);
        assert_eq!(duel.fighter(1).x, 12);
        assert_eq!(duel.fighter(1).health, 75);
    }
    duel.step([LEFT, RIGHT], false)?;
    assert_eq!(frame(&duel, 0), Some(6));
    assert_eq!(duel.boxes(0).hit, None);
    assert_eq!(duel.fighter(1).x, 16);
    duel.step([LEFT, RIGHT], false)?;
    assert_eq!(frame(&duel, 0), None);
    assert_eq!(duel.fighter(0).x, -16);
    Ok(())
}

#[test]
fn clash_consumes_contacts_and_freeze_keeps_a_queued_press() -> Result<(), DuelError> {
    let mut rules = rules();
    rules.strike.hitbox.x = 8;
    let mut duel = Duel::new(rules)?;
    duel.step([ATTACK; 2], false)?;
    duel.step([IDLE; 2], false)?;
    duel.step([IDLE; 2], false)?;
    assert_eq!(duel.hitstop(), 2);
    for index in 0..2 {
        assert_eq!(duel.fighter(index).health, 100);
        assert!(duel.fighter(index).attack.unwrap().connected);
    }
    duel.step([IDLE, ATTACK], false)?;
    duel.step([IDLE; 2], false)?;
    assert_eq!(duel.round_tick(), 3);
    assert_eq!(duel.fighter(1).buffered_until, Some(8));

    for next in 4..8 {
        duel.step([IDLE; 2], false)?;
        assert_eq!(duel.round_tick(), next);
        assert_eq!(duel.hitstop(), 0);
    }
    duel.step([IDLE; 2], false)?;
    assert_eq!(duel.round_tick(), 8);
    assert_eq!(frame(&duel, 0), None);
    assert_eq!(frame(&duel, 1), Some(0));
    assert_eq!(duel.fighter(1).buffered_until, None);
    Ok(())
}

#[test]
fn attack_buffer_expires_and_is_consumable_on_its_final_tick() -> Result<(), DuelError> {
    let mut rules = rules();
    rules.spawn_distance = 25;
    rules.input_buffer_ticks = 2;
    rules.strike.startup = 1;
    rules.strike.active = 1;
    rules.strike.recovery = 3;
    let mut duel = Duel::new(rules)?;

    for pressed in [true, true, false, false, false, false] {
        duel.step(
            [
                DuelInput {
                    attack_pressed: pressed,
                    ..IDLE
                },
                IDLE,
            ],
            false,
        )?;
    }
    assert_eq!(frame(&duel, 0), None);
    assert_eq!(duel.fighter(0).buffered_until, None);

    for pressed in [true, false, false, true, false] {
        duel.step(
            [
                DuelInput {
                    attack_pressed: pressed,
                    ..IDLE
                },
                IDLE,
            ],
            false,
        )?;
    }
    assert_eq!(duel.round_tick(), 11);
    assert_eq!(frame(&duel, 0), Some(4));
    assert_eq!(duel.fighter(0).buffered_until, Some(12));
    duel.step([IDLE; 2], false)?;
    assert_eq!(frame(&duel, 0), Some(0));
    assert_eq!(duel.fighter(0).buffered_until, None);
    Ok(())
}

#[test]
fn trades_simultaneously_damage_interrupt_and_knock_out() -> Result<(), DuelError> {
    for (max_health, health, outcome) in
        [(100, 75, DuelOutcome::Running), (25, 0, DuelOutcome::Draw)]
    {
        let mut rules = rules();
        rules.max_health = max_health;
        rules.strike.startup = 0;
        let mut duel = Duel::new(rules)?;
        duel.step([ATTACK; 2], false)?;
        assert_eq!(duel.outcome(), outcome);
        assert_eq!(duel.hitstop(), 2);
        assert_eq!(duel.fighters.map(|fighter| fighter.health), [health; 2]);
        assert_eq!(duel.fighters.map(|fighter| fighter.hitstun), [3; 2]);
        assert_eq!(duel.fighters.map(|fighter| fighter.attack), [None; 2]);
    }
    Ok(())
}

#[test]
fn traded_hitboxes_survive_cancellation_and_restore_during_hitstop() -> Result<(), DuelError> {
    let mut rules = rules();
    rules.strike.startup = 0;
    let mut duel = Duel::new(rules)?;
    duel.step([ATTACK; 2], false)?;
    let hits = [0, 1].map(|player| duel.boxes(player).hit.unwrap());
    assert_eq!(hits.map(|hit| hit.x), [5, -5]);
    assert_eq!(duel.fighters.map(|fighter| fighter.attack), [None; 2]);

    let snapshot = duel.snapshot();
    assert_eq!(snapshot.frozen_hitboxes, hits.map(Some));
    let mut restored = Duel::new(rules)?;
    for (frozen_hitboxes, field) in [
        ([None; 2], "frozen hitboxes"),
        (
            [Some(DuelBox { x: 0, ..hits[0] }), Some(hits[1])],
            "frozen hitboxes",
        ),
        ([None, Some(hits[1])], "input replay"),
    ] {
        let mut bad = snapshot.clone();
        bad.frozen_hitboxes = frozen_hitboxes;
        assert_eq!(duel.restore(bad), Err(DuelError::SnapshotState(field)));
        assert_eq!(duel.snapshot(), snapshot);
    }

    restored.restore(snapshot.clone())?;
    assert_eq!(
        [0, 1].map(|player| restored.boxes(player).hit),
        hits.map(Some)
    );
    restored.step([IDLE; 2], false)?;
    assert_eq!(
        [0, 1].map(|player| restored.boxes(player).hit),
        hits.map(Some)
    );
    restored.step([IDLE; 2], false)?;
    assert_eq!([0, 1].map(|player| restored.boxes(player).hit), [None; 2]);
    let mut stale = restored.snapshot();
    stale.frozen_hitboxes = hits.map(Some);
    assert_eq!(
        restored.restore(stale),
        Err(DuelError::SnapshotState("frozen hitboxes"))
    );

    restored.restore(snapshot)?;
    restored.step([IDLE; 2], true)?;
    assert_eq!(restored.snapshot().frozen_hitboxes, [None; 2]);

    rules.strike.hitstop = 0;
    let mut instant = Duel::new(rules)?;
    instant.step([ATTACK; 2], false)?;
    assert_eq!(instant.snapshot().frozen_hitboxes, [None; 2]);
    Ok(())
}

#[test]
fn push_resolves_and_clamps_at_both_stage_edges() -> Result<(), DuelError> {
    let mut duel = Duel::new(rules())?;
    for _ in 0..6 {
        duel.step([RIGHT, LEFT], false)?;
    }
    assert_eq!(duel.fighters.map(|fighter| fighter.x), [-4, 4]);
    assert!(!duel.boxes(0).push.overlaps(duel.boxes(1).push));
    for (input, centers) in [(LEFT, [-96, -88]), (RIGHT, [88, 96])] {
        for _ in 0..60 {
            duel.step([input; 2], false)?;
        }
        assert_eq!(duel.fighters.map(|fighter| fighter.x), centers);
        assert!(!duel.boxes(0).push.overlaps(duel.boxes(1).push));
    }
    Ok(())
}

#[test]
fn crossover_updates_facing_except_during_an_attack() -> Result<(), DuelError> {
    let mut rules = rules();
    rules.walk_speed = 40;
    rules.hurtbox.x = 2;
    let mut duel = Duel::new(rules)?;
    duel.step([ATTACK, LEFT], false)?;
    assert_eq!(duel.fighters.map(|fighter| fighter.x), [-12, -28]);
    assert_eq!(duel.fighters.map(|fighter| fighter.facing), [1, 1]);
    for _ in 0..2 {
        duel.step([IDLE; 2], false)?;
    }
    assert_eq!(duel.boxes(0).hit.unwrap().x, 5);
    assert_eq!(duel.fighter(1).health, 100);
    for _ in 0..5 {
        duel.step([IDLE; 2], false)?;
    }
    assert_eq!(duel.fighters.map(|fighter| fighter.facing), [-1, 1]);
    assert_eq!(duel.boxes(0).hurt.x, -14);
    duel.step([ATTACK, IDLE], false)?;
    for _ in 0..2 {
        duel.step([IDLE; 2], false)?;
    }
    assert_eq!(duel.boxes(0).hit.unwrap().x, -29);
    assert_eq!(duel.fighter(1).health, 75);
    Ok(())
}

#[test]
fn timeout_and_knockout_freeze_combat_until_reset() -> Result<(), DuelError> {
    for (limit, attack, damage, expected) in [
        (4, true, 25, DuelOutcome::PlayerTwo),
        (4, false, 25, DuelOutcome::Draw),
        (20, true, 100, DuelOutcome::PlayerTwo),
    ] {
        let mut rules = rules();
        rules.round_ticks = limit;
        rules.strike.damage = damage;
        let mut duel = Duel::new(rules)?;
        let input = if attack { ATTACK } else { IDLE };
        duel.step([IDLE, input], false)?;
        for _ in 0..10 {
            duel.step([IDLE; 2], false)?;
        }
        assert_eq!(duel.outcome(), expected);
        assert_eq!(duel.round_tick(), if damage == 100 { 3 } else { 4 });
        assert_eq!(duel.hitstop(), 0);
        let fighters = duel.fighters;
        duel.step([ATTACK, LEFT], false)?;
        assert_eq!(duel.fighters, fighters);
        duel.step([ATTACK; 2], true)?;
        assert_eq!(duel.fighters, starting_fighters(rules));
        assert_eq!(duel.outcome(), DuelOutcome::Running);
        assert_eq!(duel.round_tick(), 0);
        assert!(duel.history().next_back().unwrap().reset);
    }
    Ok(())
}

#[test]
fn restores_bounded_history_and_continues_the_same_fixed_state() -> Result<(), DuelError> {
    let mut rules = rules();
    rules.round_ticks *= 5;
    let mut first = Duel::new(rules)?;
    let mut repeated = Duel::new(rules)?;
    let mut restored = Duel::new(rules)?;
    let mut checkpoint = Duel::new(rules)?;
    for tick in 1..=250 {
        let command = |shift| DuelInput {
            left: (tick + shift) % 23 < 9,
            right: (tick + shift) % 23 >= 12,
            attack_pressed: (tick + shift) % 5 == 0,
        };
        let inputs = [command(0), command(13)];
        let reset = tick % 87 == 0;
        first.step(inputs, reset)?;
        repeated.step(inputs, reset)?;
        restored.step(inputs, reset)?;
        let state = first.snapshot();
        assert_eq!(repeated.snapshot(), state);
        assert_eq!(restored.snapshot(), state);
        assert_eq!(
            state.history.len(),
            (tick as usize).min(DUEL_HISTORY_CAPACITY)
        );
        if tick % 7 == 0 {
            restored.restore(state.clone())?;
        }
        checkpoint.restore(state)?;
    }
    assert_eq!(restored.snapshot(), checkpoint.snapshot());
    Ok(())
}

#[test]
fn corrupted_snapshots_fail_without_mutating_current_state() -> Result<(), DuelError> {
    let rules = rules();
    let mut duel = Duel::new(rules)?;
    for _ in 0..40 {
        duel.step([IDLE; 2], false)?;
    }
    let good = duel.snapshot();
    for corrupt in [
        |state: &mut DuelSnapshot| state.version += 1,
        |state: &mut DuelSnapshot| state.rules.walk_speed += 1,
        |state: &mut DuelSnapshot| state.round_tick = u32::MAX,
        |state: &mut DuelSnapshot| state.hitstop = u8::MAX,
        |state: &mut DuelSnapshot| state.outcome = DuelOutcome::PlayerOne,
        |state: &mut DuelSnapshot| state.fighters[0].x = i32::MIN,
        |state: &mut DuelSnapshot| state.fighters[0].x = state.fighters[1].x,
        |state: &mut DuelSnapshot| state.fighters[0].facing = -1,
        |state: &mut DuelSnapshot| state.fighters[0].health -= 1,
        |state: &mut DuelSnapshot| {
            state.fighters[0].attack = Some(DuelAttack {
                frame: 0,
                connected: true,
            })
        },
        |state: &mut DuelSnapshot| state.fighters[0].buffered_until = Some(state.round_tick),
        |state: &mut DuelSnapshot| state.history[0].tick += 1,
        |state: &mut DuelSnapshot| state.history[0].reset = true,
    ] {
        let mut bad = good.clone();
        corrupt(&mut bad);
        assert!(duel.restore(bad).is_err());
        assert_eq!(duel.snapshot(), good);
    }

    duel.step([IDLE; 2], true)?;
    duel.step([ATTACK, IDLE], false)?;
    let good = duel.snapshot();
    let mut forged = good.clone();
    forged.fighters[1].x += 1;
    assert_eq!(
        duel.restore(forged),
        Err(DuelError::SnapshotState("input replay"))
    );
    assert_eq!(duel.snapshot(), good);
    Ok(())
}

#[test]
fn rejects_unsupported_geometry_rules_and_empty_active_window() {
    for corrupt in [
        |rules: &mut DuelRules| rules.arena_half_width = i32::MAX,
        |rules: &mut DuelRules| rules.push_half_width = 0,
        |rules: &mut DuelRules| rules.spawn_distance = 3,
        |rules: &mut DuelRules| rules.spawn_distance = 97,
        |rules: &mut DuelRules| rules.walk_speed = -1,
        |rules: &mut DuelRules| rules.round_ticks = 0,
        |rules: &mut DuelRules| rules.hurtbox.y = 5,
        |rules: &mut DuelRules| rules.hurtbox.half_width = 0,
        |rules: &mut DuelRules| rules.strike.hitbox.x = 0,
        |rules: &mut DuelRules| rules.strike.hitbox.x = i32::MAX,
        |rules: &mut DuelRules| rules.strike.active = 0,
        |rules: &mut DuelRules| rules.strike.damage = 0,
    ] {
        let mut rules = rules();
        corrupt(&mut rules);
        assert!(matches!(Duel::new(rules), Err(DuelError::Setting(_))));
    }
}

#[test]
fn exhausted_tick_does_not_change_state() -> Result<(), DuelError> {
    let mut duel = Duel::new(rules())?;
    for _ in 0..DUEL_HISTORY_CAPACITY {
        duel.step([IDLE; 2], false)?;
    }
    let mut good = duel.snapshot();
    good.tick = u64::MAX;
    for (index, frame) in good.history.iter_mut().enumerate() {
        frame.tick = good.tick - (DUEL_HISTORY_CAPACITY - index - 1) as u64;
    }
    duel.restore(good.clone())?;
    assert_eq!(duel.step([ATTACK; 2], true), Err(DuelError::TickOverflow));
    assert_eq!(duel.snapshot(), good);
    Ok(())
}
