use anyhow::{Result, ensure};
use glam::Vec3;
#[cfg(feature = "luau")]
use zeph_luau::{Actor, Capabilities, Command, Script};
use zeph_schedule::{Access, FIXED_HZ, Phase, SystemContext, SystemError};

use crate::{EntityId, LocalTransform, Pose, Runtime, Visual};

const GRANTS: [u32; 3] = [1, 2, 3];

struct Motion {
    actors: [EntityId; GRANTS.len()],
    #[cfg(feature = "luau")]
    script: Script,
}

impl Runtime {
    pub fn spawn_scripted_motion(
        &mut self,
        #[cfg(feature = "luau")] name: &str,
        #[cfg(feature = "luau")] source: &str,
    ) -> Result<()> {
        ensure!(
            self.resources.get::<Motion>().is_none(),
            "scene already has scripted actors"
        );
        ensure!(
            self.with_render_world(|world| world.tick()) == 0,
            "scripted motion must be bound before the first fixed update"
        );
        #[cfg(feature = "luau")]
        let script = Script::new(
            name,
            source,
            Capabilities {
                read_positions: true,
                move_actors: true,
            },
        )?;
        let mut actors = Vec::with_capacity(GRANTS.len());
        for (index, id) in GRANTS.into_iter().enumerate() {
            actors.push(self.spawn(
                None,
                LocalTransform {
                    translation: formation(0, id),
                    scale: Vec3::splat(0.20),
                    ..Default::default()
                },
                None,
                Some(Visual::ScriptedActor(index as u8)),
            )?);
        }
        self.resources.insert(Motion {
            actors: actors.try_into().expect("one actor per grant"),
            #[cfg(feature = "luau")]
            script,
        });
        self.schedule.add_system(
            Phase::FixedUpdate,
            "scripted motion",
            Access::new().write::<Pose>().write_resource::<Motion>(),
            step,
        );
        Ok(())
    }

    pub(super) fn is_scripted_actor(&self, entity: EntityId) -> bool {
        self.resources
            .get::<Motion>()
            .is_some_and(|motion| motion.actors.contains(&entity))
    }
}

fn formation(tick: u64, id: u32) -> Vec3 {
    let id = f64::from(id);
    let phase = (id - 1.0) * std::f64::consts::TAU / 3.0;
    let angle = tick as f64 / f64::from(FIXED_HZ) * (0.95 + id * 0.12) + phase;
    Vec3::new(
        (1.35 * angle.cos()) as f32,
        (0.46 + 0.20 * (2.0 * angle + phase).sin()) as f32,
        (0.90 * angle.sin()) as f32,
    )
}

fn step(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let tick = context.time().tick;
    let entities = context.resources.get::<Motion>()?.actors;
    #[cfg(feature = "luau")]
    let positions = {
        let mut actors = GRANTS.map(|id| Actor {
            id,
            position: [0.0; 3],
            movable: true,
        });
        for (actor, entity) in actors.iter_mut().zip(entities) {
            actor.position = context
                .components
                .get::<Pose>(entity)?
                .current
                .translation
                .to_array();
        }
        let mut motion = context.resources.get_mut::<Motion>()?;
        let commands = motion
            .script
            .step(tick, &actors)
            .map_err(|error| SystemError::Execution(Box::new(error)))?;
        validate_commands(commands)
            .map_err(|error| SystemError::Execution(error.into_boxed_dyn_error()))?
    };
    #[cfg(not(feature = "luau"))]
    let positions = GRANTS.map(|id| Some(formation(tick, id)));

    for (entity, position) in entities.into_iter().zip(positions) {
        let mut pose = context.components.get_mut::<Pose>(entity)?;
        pose.previous = pose.current;
        if let Some(position) = position {
            pose.current.translation = position;
        }
    }
    Ok(())
}

#[cfg(feature = "luau")]
fn validate_commands(commands: &[Command]) -> Result<[Option<Vec3>; GRANTS.len()]> {
    ensure!(
        commands.len() <= GRANTS.len(),
        "too many scripted motion commands"
    );
    let mut positions = [None; GRANTS.len()];
    for command in commands {
        let index = GRANTS
            .iter()
            .position(|id| *id == command.id)
            .ok_or_else(|| anyhow::anyhow!("unknown scripted actor handle {}", command.id))?;
        ensure!(positions[index].is_none(), "duplicate scripted actor move");
        let position = Vec3::from_array(command.position);
        ensure!(
            position.abs().cmple(Vec3::splat(8.0)).all(),
            "scripted actor position is outside scene bounds"
        );
        positions[index] = Some(position);
    }
    Ok(positions)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn formation_moves_each_grant_and_replays_fixed_ticks() -> Result<()> {
        let replay = |parts| -> Result<_> {
            let mut runtime = Runtime::default();
            runtime.spawn_scripted_motion(
                #[cfg(feature = "luau")]
                "script/formation",
                #[cfg(feature = "luau")]
                include_str!("../../../projects/showcase/assets/script/formation.luau"),
            )?;
            let mut samples = Vec::new();
            let frame = Duration::from_nanos(16_666_668) / parts;
            for tick in 1..=120 {
                for _ in 1..parts {
                    runtime.advance(frame)?;
                }
                runtime.advance_current_pose(frame)?;
                runtime.with_render_world(|world| {
                    assert_eq!(world.tick(), tick);
                    assert_eq!(world.instances().len(), GRANTS.len());
                    let mut positions = [Vec3::ZERO; GRANTS.len()];
                    for ((instance, output), id) in
                        world.instances().iter().zip(&mut positions).zip(GRANTS)
                    {
                        assert_eq!(instance.visual, Visual::ScriptedActor((id - 1) as u8));
                        *output = instance.transform.transform_point3(Vec3::ZERO);
                        assert!(output.abs_diff_eq(formation(tick, id), 1e-6));
                    }
                    samples.push(positions);
                });
            }
            Ok(samples)
        };
        let samples = replay(1)?;
        assert_eq!(samples, replay(3)?);
        for (start, end) in samples[0].into_iter().zip(samples[119]) {
            assert!(start.distance(end) > 0.9);
        }
        Ok(())
    }

    #[cfg(feature = "luau")]
    #[test]
    fn tick_batch_reads_current_poses_and_preserves_omitted_actors() -> Result<()> {
        let source = "
            local previous_tick = 0
            return function(tick, actors)
                assert(tick == previous_tick + 1 and #actors == 3)
                previous_tick = tick
                if tick == 1 then
                    local id, x, y, z = actors[2][1], actors[2][2], actors[2][3], actors[2][4]
                    return {{id, x + 1, y, z}}
                end
                return {}
            end
        ";
        let mut runtime = Runtime::default();
        runtime.spawn_scripted_motion("partial-move", source)?;
        let snapshot = |runtime: &Runtime| {
            runtime.with_render_world(|world| {
                world
                    .instances()
                    .iter()
                    .map(|instance| instance.transform.transform_point3(Vec3::ZERO))
                    .collect::<Vec<_>>()
            })
        };
        runtime.advance_current_pose(Duration::ZERO)?;
        let mut expected = snapshot(&runtime);
        expected[1].x += 1.0;
        runtime.advance_current_pose(Duration::from_nanos(16_666_667))?;
        assert_eq!(snapshot(&runtime), expected);
        runtime.advance(Duration::from_nanos(16_666_667))?;
        assert_eq!(snapshot(&runtime), expected);
        Ok(())
    }

    #[cfg(feature = "luau")]
    #[test]
    fn invalid_command_keeps_all_actor_poses() -> Result<()> {
        let source = "
            return function(_, actors)
                return {{actors[1][1], 1, 2, 3}, {actors[2][1], 1, 2, 9}}
            end
        ";
        let mut runtime = Runtime::default();
        runtime.spawn_scripted_motion("invalid-formation", source)?;
        let actors = runtime.resources.get::<Motion>().unwrap().actors;
        let error = runtime
            .advance_current_pose(Duration::from_millis(17))
            .unwrap_err();
        assert!(format!("{error:#}").contains("outside scene bounds"));
        for (entity, id) in actors.into_iter().zip(GRANTS) {
            let pose = runtime.world.get::<Pose>(entity)?;
            assert_eq!(pose.current.translation, formation(0, id));
            assert_eq!(pose.previous.translation, pose.current.translation);
        }
        Ok(())
    }
}
