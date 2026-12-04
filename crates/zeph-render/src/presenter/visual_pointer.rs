use std::iter;

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use zeph_rhi::Extent;
use zeph_scene::{EntityId, Runtime};

use super::SceneRenderer;
use crate::behavior_machine_runtime::BehaviorMachines;

mod area;

const DEPTH_EPSILON: f32 = 1e-5;

impl SceneRenderer {
    pub fn uses_pointer_outlines(&self) -> bool {
        self.surfaces.uses_hover_outlines()
    }

    pub fn uses_visual_pointer(&self) -> bool {
        self.behavior_visual_pointer || self.script_visual_pointer || self.uses_pointer_outlines()
    }

    /// Resolves the foremost visual in the last displayed frame, in render pixels.
    pub fn update_pointer_outline(&mut self, extent: Extent, cursor: Option<[f64; 2]>) -> bool {
        self.uses_pointer_outlines() && self.update_visual_pointer(extent, cursor)
    }

    /// Samples pointer coverage from the displayed geometry and pointer areas.
    /// Returns whether an outline changed.
    pub fn update_visual_pointer(&mut self, extent: Extent, cursor: Option<[f64; 2]>) -> bool {
        if !self.uses_visual_pointer() {
            return false;
        }
        let hovered = cursor.and_then(|point| {
            if self.menu().is_some_and(|menu| {
                let ui = menu.ui();
                menu.captures_gameplay()
                    || ui.layer_policy().capture_pointer
                    || ui.captures(0)
                    || ui.has_pointer_target(point.map(|n| n as f32))
            }) {
                return None;
            }
            let frame = self.authored_pick_frame(extent)?;
            let visual = frame.closest_covered(point, |entity, slot| {
                self.surfaces.hover_sprite_mask(entity, slot)
            });
            let clip_from_world = Mat4::from_cols_array_2d(&frame.view().clip_from_world());
            let runtime = self.runtime.as_ref()?;
            let (entity, depth) = select_target(runtime, extent, point, clip_from_world, visual)?;
            let terrain = self.terrain_hit(extent, point).and_then(|terrain| {
                let clip = clip_from_world * Vec3::from_array(terrain).extend(1.0);
                (clip.w > 0.0).then(|| clip.z / clip.w)
            });
            not_behind(depth, terrain).then_some(entity)
        });
        self.set_gameplay_visual_pointer(hovered);
        self.surfaces.set_hovered_outline(hovered)
    }

    pub(crate) fn gameplay_visual_pointer(&self) -> Option<EntityId> {
        if self.script_visual_pointer {
            return self.script_pointer_target;
        }
        if !self.behavior_visual_pointer {
            return None;
        }
        self.runtime
            .as_ref()?
            .read_fixed_gameplay::<BehaviorMachines, _>(BehaviorMachines::pointer_target)
            .flatten()
    }

    pub(crate) fn gameplay_visual_pointer_name(&self, entity: EntityId) -> Option<&str> {
        self.authored_geometry.as_ref()?.name(entity)
    }

    pub(crate) fn spawned_visual_pointer_address(&self, entity: EntityId) -> Option<(u64, u32)> {
        (self.script_pointer_target == Some(entity))
            .then_some(self.script_pointer_spawned_address)
            .flatten()
    }

    pub(crate) fn replay_visual_pointer(&mut self, target: Option<&str>) -> Result<()> {
        let entity = target
            .map(|name| {
                self.authored_geometry
                    .as_ref()
                    .and_then(|geometry| geometry.entities().find(|(_, id)| *id == name))
                    .map(|(entity, _)| entity)
                    .with_context(|| format!("unknown recorded visual pointer target {name:?}"))
            })
            .transpose()?;
        ensure!(
            entity.is_none_or(|entity| self
                .runtime
                .as_ref()
                .is_some_and(|runtime| can_receive_pointer(runtime, entity))),
            "recorded pointer target has no visible visual or Pointer Area"
        );
        ensure!(
            self.set_gameplay_visual_pointer(entity),
            "recorded visual pointer target has no gameplay pointer listener"
        );
        Ok(())
    }

    pub(crate) fn replay_spawned_visual_pointer(
        &mut self,
        instance: u64,
        member: u32,
    ) -> Result<()> {
        ensure!(
            self.script_visual_pointer,
            "scene has no visual pointer script events"
        );
        let entity = self.runtime.as_ref().and_then(|runtime| {
                runtime.spawned_visual_pointer_entity(instance, member)
                    .filter(|&entity| can_receive_pointer(runtime, entity))
        }).with_context(|| format!("unknown recorded visual pointer target in prefab instance {instance}, member {member}"))?;
        self.set_gameplay_visual_pointer(Some(entity));
        Ok(())
    }

    fn set_gameplay_visual_pointer(&mut self, target: Option<EntityId>) -> bool {
        let mut accepted = false;
        if self.behavior_visual_pointer
            && let Some(runtime) = &mut self.runtime
        {
            runtime.update_fixed_gameplay::<BehaviorMachines>(|machines| {
                accepted = machines.set_pointer_target(target);
            });
        }
        if self.script_visual_pointer
            && let Some(runtime) = &mut self.runtime
        {
            let target = target.filter(|&entity| can_receive_pointer(runtime, entity));
            if target != self.script_pointer_target {
                self.script_pointer_spawned_address = target
                    .filter(|&entity| {
                        self.authored_geometry
                            .as_ref()
                            .and_then(|geometry| geometry.name(entity))
                            .is_none()
                    })
                    .and_then(|entity| runtime.spawned_visual_pointer_address(entity));
            }
            self.script_pointer_target = target;
            runtime.set_visual_pointer_target(target);
            accepted = true;
        }
        accepted
    }
}

fn can_receive_pointer(runtime: &Runtime, entity: EntityId) -> bool {
    runtime.is_visible_visual(entity) || runtime.is_visible_pointer_area(entity)
}

fn select_target(
    runtime: &Runtime,
    extent: Extent,
    point: [f64; 2],
    clip: Mat4,
    visual: Option<(EntityId, f32)>,
) -> Option<(EntityId, f32)> {
    let mut selected = visual.filter(|&(entity, _)| !runtime.is_visible_pointer_area(entity));
    runtime.with_visible_pointer_areas(|areas| {
        let Some(first) = areas.next() else { return };
        let Some(ray) = area::Ray::from_pointer(extent, point, clip) else {
            return;
        };
        for (entity, shape, world) in iter::once(first).chain(areas) {
            let Some(depth) = ray.depth(world, shape) else {
                continue;
            };
            if visual.is_some_and(|(foreground, foreground_depth)| {
                entity != foreground && !not_behind(depth, Some(foreground_depth))
            }) {
                continue;
            }
            if selected.is_none_or(|(best, best_depth)| {
                depth > best_depth || (depth == best_depth && entity < best)
            }) {
                selected = Some((entity, depth));
            }
        }
    });
    selected
}

fn not_behind(depth: f32, occluder: Option<f32>) -> bool {
    occluder.is_none_or(|occluder| depth + DEPTH_EPSILON >= occluder)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use glam::Vec2;
    use zeph_scene::{LocalTransform, PointerArea, Visual};

    use super::*;

    #[test]
    fn pointer_area_keeps_its_depth_when_the_owner_has_foreground_art() -> Result<()> {
        let mut runtime = Runtime::default();
        let owner = runtime.spawn(
            None,
            LocalTransform {
                translation: Vec3::new(0.0, 0.0, 0.3),
                ..Default::default()
            },
            None,
            Some(Visual::Cube),
        )?;
        runtime.insert_component(
            owner,
            PointerArea::Rectangle {
                half_size: Vec2::ONE,
            },
        )?;
        runtime.advance_current_pose(Duration::ZERO)?;
        let extent = Extent {
            width: 100,
            height: 100,
        };
        let (target, depth) = select_target(
            &runtime,
            extent,
            [50.0, 50.0],
            Mat4::IDENTITY,
            Some((owner, 0.9)),
        )
        .unwrap();
        assert_eq!(target, owner);
        assert!((depth - 0.3).abs() < 1e-6);
        assert!(!not_behind(depth, Some(0.6)));
        Ok(())
    }
}
