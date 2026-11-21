use anyhow::{Context, Result, ensure};
use glam::Vec3;
use zeph_gameplay::{Command, Gameplay, INITIAL_POSITION, MOVE};
use zeph_schedule::{Access, Phase, SystemContext, SystemError};

use crate::{EntityId, LocalTransform, Pose, Runtime, Visual};

const ACTOR_HANDLE: u64 = 1;

struct GameplayDrive {
    actor: EntityId,
    module: Gameplay,
}

impl Runtime {
    pub fn spawn_gameplay_actor(&mut self, scale: Vec3) -> Result<EntityId> {
        ensure!(
            self.resources.get::<GameplayDrive>().is_none(),
            "scene already has a gameplay actor"
        );
        ensure!(
            self.with_render_world(|world| world.tick()) == 0,
            "gameplay must be bound before the first fixed update"
        );
        let module = Gameplay::new(ACTOR_HANDLE).context("initialize static gameplay")?;
        let actor = self.spawn(
            None,
            LocalTransform {
                translation: Vec3::from_array(INITIAL_POSITION),
                scale,
                ..Default::default()
            },
            None,
            Some(Visual::GameplayActor),
        )?;
        self.resources.insert(GameplayDrive { actor, module });
        self.schedule.add_system(
            Phase::FixedUpdate,
            "gameplay",
            Access::new()
                .write::<Pose>()
                .write_resource::<GameplayDrive>(),
            step,
        );
        Ok(actor)
    }

    pub(super) fn is_gameplay_actor(&self, entity: EntityId) -> bool {
        self.resources
            .get::<GameplayDrive>()
            .is_some_and(|drive| drive.actor == entity)
    }

    /// # Safety
    /// The library must be trusted code that obeys the gameplay ABI.
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    pub unsafe fn reload_gameplay(&mut self, path: &std::path::Path) -> Result<u64> {
        let tick = self.with_render_world(|world| world.tick());
        let mut drive = self
            .resources
            .get_mut::<GameplayDrive>()
            .context("scene has no gameplay actor")?;
        unsafe { drive.module.reload_from(path) }?;
        Ok(tick)
    }
}

fn step(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let tick = context.time().tick;
    let mut drive = context.resources.get_mut::<GameplayDrive>()?;
    let commands = drive
        .module
        .step(tick)
        .map_err(|error| SystemError::Execution(Box::new(error)))?;
    let position = actor_position(commands)
        .map_err(|error| SystemError::Execution(error.into_boxed_dyn_error()))?;
    let mut pose = context.components.get_mut::<Pose>(drive.actor)?;
    pose.previous = pose.current;
    if let Some(position) = position {
        pose.current.translation = position;
    }
    Ok(())
}

fn actor_position(commands: &[Command]) -> Result<Option<Vec3>> {
    let mut position = None;
    for command in commands {
        ensure!(
            command.op == MOVE,
            "unknown gameplay command {}",
            command.op
        );
        ensure!(
            command.entity == ACTOR_HANDLE,
            "unknown gameplay entity handle {}",
            command.entity
        );
        let next = Vec3::from_array(command.position);
        ensure!(
            next.abs().cmple(Vec3::splat(100.0)).all(),
            "invalid gameplay actor position"
        );
        position = Some(next);
    }
    Ok(position)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn gameplay_replays_fixed_ticks_and_extracts_interpolated_pose() -> Result<()> {
        let initial = Vec3::from_array(INITIAL_POSITION);
        let mut runtime = Runtime::default();
        let actor = runtime.spawn_gameplay_actor(Vec3::ONE)?;
        let position = |runtime: &Runtime, tick| {
            runtime.with_render_world(|world| {
                assert_eq!(world.tick(), tick);
                assert_eq!(world.instances().len(), 1);
                assert_eq!(world.instances()[0].entity, actor);
                world.instances()[0].transform.transform_point3(Vec3::ZERO)
            })
        };
        runtime.advance(Duration::ZERO)?;
        assert_eq!(position(&runtime, 0), initial);
        runtime.advance(Duration::from_millis(25))?;
        let interpolated = position(&runtime, 1);
        runtime.advance_current_pose(Duration::ZERO)?;
        let first = position(&runtime, 1);
        assert!(initial.x < interpolated.x && interpolated.x < first.x);
        assert!((interpolated.x - (initial.x + first.x) * 0.5).abs() < 1e-6);

        let replay = |frames_per_tick| -> Result<_> {
            let mut runtime = Runtime::default();
            runtime.spawn_gameplay_actor(Vec3::ONE)?;
            let mut positions = Vec::new();
            let fixed_step = Duration::from_nanos(16_666_668);
            let frame = fixed_step / frames_per_tick;
            for tick in 1..=240 {
                for _ in 1..frames_per_tick {
                    runtime.advance(frame)?;
                }
                runtime.advance_current_pose(frame)?;
                positions.push(runtime.with_render_world(|world| {
                    assert_eq!(world.tick(), tick);
                    world.instances()[0].transform.transform_point3(Vec3::ZERO)
                }));
            }
            Ok(positions)
        };
        let replayed = replay(1)?;
        assert_eq!(replayed, replay(3)?);
        assert!(replayed[59].x.abs() < 1e-6);
        assert_eq!(replayed[119], Vec3::new(-initial.x, initial.y, initial.z));
        assert_eq!(replayed[239], initial);
        Ok(())
    }

    #[test]
    fn rejects_invalid_command_batches() -> Result<()> {
        let valid = Command {
            entity: ACTOR_HANDLE,
            position: INITIAL_POSITION,
            op: MOVE,
        };
        assert_eq!(actor_position(&[])?, None);
        assert_eq!(
            actor_position(&[valid])?,
            Some(Vec3::from_array(INITIAL_POSITION))
        );
        let next = Command {
            position: [1.0, 2.0, 3.0],
            ..valid
        };
        assert_eq!(
            actor_position(&[valid, next])?,
            Some(Vec3::from_array(next.position))
        );
        for invalid in [
            Command { entity: 0, ..valid },
            Command { op: 0, ..valid },
            Command {
                position: [f32::NAN; 3],
                ..valid
            },
            Command {
                position: [f32::MAX; 3],
                ..valid
            },
        ] {
            assert!(actor_position(&[invalid]).is_err());
            assert!(actor_position(&[valid, invalid]).is_err());
        }
        Ok(())
    }
}
