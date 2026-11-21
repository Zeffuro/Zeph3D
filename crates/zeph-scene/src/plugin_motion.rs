use anyhow::{Result, ensure};
use glam::Vec3;
use zeph_schedule::{Access, Phase, SystemContext, SystemError};
#[cfg(feature = "wasm")]
use zeph_wasm::{Actor, Capabilities, Command, Plugin};

use crate::{EntityId, LocalTransform, Pose, Runtime, Visual};

const ACTORS: [u32; 3] = [1, 2, 3];

struct Motion {
    entities: [EntityId; ACTORS.len()],
    #[cfg(feature = "wasm")]
    plugin: Plugin,
}

impl Runtime {
    pub fn spawn_plugin_motion(&mut self, #[cfg(feature = "wasm")] bytes: &[u8]) -> Result<()> {
        ensure!(
            self.resources.get::<Motion>().is_none(),
            "scene already has plugin actors"
        );
        ensure!(
            self.with_render_world(|world| world.tick()) == 0,
            "plugin motion must be bound before the first fixed update"
        );
        #[cfg(feature = "wasm")]
        let plugin = Plugin::new(
            bytes,
            Capabilities {
                read_positions: true,
                move_actors: true,
            },
        )?;
        let mut entities = Vec::with_capacity(ACTORS.len());
        for id in ACTORS {
            entities.push(self.spawn(
                None,
                LocalTransform {
                    translation: shuttle(0, id),
                    ..Default::default()
                },
                None,
                Some(Visual::PluginActor((id - 1) as u8)),
            )?);
        }
        self.resources.insert(Motion {
            entities: entities.try_into().expect("one entity per plugin actor"),
            #[cfg(feature = "wasm")]
            plugin,
        });
        self.schedule.add_system(
            Phase::FixedUpdate,
            "plugin motion",
            Access::new().write::<Pose>().write_resource::<Motion>(),
            step,
        );
        Ok(())
    }

    pub(super) fn is_plugin_actor(&self, entity: EntityId) -> bool {
        self.resources
            .get::<Motion>()
            .is_some_and(|motion| motion.entities.contains(&entity))
    }
}

fn shuttle(tick: u64, id: u32) -> Vec3 {
    let lane = id - 1;
    let phase = (tick % 120 + u64::from(lane) * 30) % 120;
    Vec3::new(
        (phase.min(120 - phase) as f32 - 30.0) * 0.0625,
        0.375,
        (lane as f32 - 1.0) * 0.875,
    )
}

fn step(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let tick = context.time().tick;
    let entities = context.resources.get::<Motion>()?.entities;
    #[cfg(feature = "wasm")]
    let positions = {
        let mut actors = ACTORS.map(|id| Actor {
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
        motion
            .plugin
            .step(tick, &actors)
            .and_then(validate_commands)
            .map_err(|error| SystemError::Execution(error.into_boxed_dyn_error()))?
    };
    #[cfg(not(feature = "wasm"))]
    let positions = ACTORS.map(|id| Some(shuttle(tick, id)));

    for (entity, position) in entities.into_iter().zip(positions) {
        let mut pose = context.components.get_mut::<Pose>(entity)?;
        pose.previous = pose.current;
        if let Some(position) = position {
            pose.current.translation = position;
        }
    }
    Ok(())
}

#[cfg(feature = "wasm")]
fn validate_commands(commands: &[Command]) -> Result<[Option<Vec3>; ACTORS.len()]> {
    let mut positions = [None; ACTORS.len()];
    for command in commands {
        let index = ACTORS
            .iter()
            .position(|id| *id == command.id)
            .ok_or_else(|| anyhow::anyhow!("unknown plugin actor handle {}", command.id))?;
        ensure!(positions[index].is_none(), "duplicate plugin actor move");
        let position = Vec3::from_array(command.position);
        ensure!(
            position.abs().cmple(Vec3::splat(8.0)).all(),
            "plugin actor position is outside scene bounds"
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
    fn showcase_shuttles_follow_the_same_path_at_different_frame_cadences() -> Result<()> {
        for frame_parts in [1, 3] {
            let mut runtime = Runtime::default();
            runtime.spawn_plugin_motion(
                #[cfg(feature = "wasm")]
                include_bytes!("../../../projects/showcase/assets/plugin/shuttle.wasm"),
            )?;
            runtime.advance_current_pose(Duration::ZERO)?;
            let frame = Duration::from_nanos(16_666_668) / frame_parts;
            for tick in 0..=240 {
                if tick != 0 {
                    for _ in 1..frame_parts {
                        assert_eq!(runtime.advance(frame)?.fixed_steps, 0);
                    }
                    assert_eq!(runtime.advance_current_pose(frame)?.fixed_steps, 1);
                }
                runtime.with_render_world(|world| {
                    assert_eq!(world.tick(), tick);
                    assert_eq!(world.instances().len(), ACTORS.len());
                    for (instance, id) in world.instances().iter().zip(ACTORS) {
                        assert_eq!(instance.visual, Visual::PluginActor((id - 1) as u8));
                        assert_eq!(
                            instance.transform.transform_point3(Vec3::ZERO),
                            shuttle(tick, id)
                        );
                    }
                });
            }
        }
        Ok(())
    }

    #[cfg(feature = "wasm")]
    #[test]
    fn guest_moves_use_the_fixed_snapshot_and_validate_the_entire_batch() -> Result<()> {
        let bytes = wat::parse_str(
            r#"(module
                (import "zeph_v1" "position" (func $position (param i32 i32) (result f32)))
                (import "zeph_v1" "move_actor" (func $move_actor (param i32 f32 f32 f32)))
                (func (export "abi_version") (result i32) i32.const 1)
                (func (export "update") (param $tick i64)
                    (if (i64.le_u (local.get $tick) (i64.const 2))
                        (then
                            (call $move_actor (i32.const 2)
                                (f32.add (call $position (i32.const 2) (i32.const 0)) (f32.const 1))
                                (call $position (i32.const 2) (i32.const 1))
                                (call $position (i32.const 2) (i32.const 2))))
                        (else
                            (call $move_actor (i32.const 1) (f32.const 1) (f32.const 2) (f32.const 3))
                            (call $move_actor (i32.const 2) (f32.const 1) (f32.const 2) (f32.const 9))))))
            "#,
        )?;
        let mut runtime = Runtime::default();
        runtime.spawn_plugin_motion(&bytes)?;
        let entities = runtime.resources.get::<Motion>().unwrap().entities;
        let poses = |runtime: &Runtime| -> Result<_> {
            let mut transforms = [(Vec3::ZERO, Vec3::ZERO); ACTORS.len()];
            for (entity, output) in entities.into_iter().zip(&mut transforms) {
                let pose = runtime.world.get::<Pose>(entity)?;
                *output = (pose.previous.translation, pose.current.translation);
            }
            Ok(transforms)
        };
        let mut expected = poses(&runtime)?;
        expected[1].1.x += 1.0;
        let frame = Duration::from_nanos(16_666_667);
        runtime.advance_current_pose(frame)?;
        assert_eq!(poses(&runtime)?, expected);
        expected[1].0 = expected[1].1;
        expected[1].1.x += 1.0;
        runtime.advance_current_pose(frame)?;
        assert_eq!(poses(&runtime)?, expected);
        let error = runtime.advance_current_pose(frame).unwrap_err();
        assert!(
            format!("{error:#}").contains("outside scene bounds"),
            "{error:#}"
        );
        assert_eq!(poses(&runtime)?, expected);
        Ok(())
    }
}
