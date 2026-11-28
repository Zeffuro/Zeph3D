use std::{collections::HashSet, time::Duration};

use anyhow::Result;
use glam::Vec3;
use zeph_scene::{EntityId, Runtime};

use crate::{EntityScene, picking::AuthoredGeometry};

use super::{AuthoredIndexed, Bounds};

#[cfg(all(test, any(feature = "luau", feature = "wasm")))]
mod tests;

pub(super) struct RuntimeMotion {
    placements: Vec<Placement>,
    samples: Vec<Option<Vec3>>,
    previous: Vec<Option<Vec3>>,
    inactive: Vec<usize>,
    static_bounds: Bounds,
}

struct Placement {
    entity: EntityId,
    slot: usize,
    geometry_center: Vec3,
    sway_extent: Vec3,
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn prepare_script_motion(
        &mut self,
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
    ) -> Result<()> {
        if !(scene.has_luau_scripts() && cfg!(feature = "luau")
            || scene.has_wasm_scripts() && cfg!(feature = "wasm"))
        {
            return Ok(());
        }
        let (order, parents) = scene.layout()?;
        let mut moving = HashSet::new();
        for index in order {
            let entity = &scene.entities[index];
            if (cfg!(feature = "luau") && entity.components.active_luau().is_some())
                || (cfg!(feature = "wasm") && entity.components.active_wasm().is_some())
                || parents[index]
                    .is_some_and(|parent| moving.contains(scene.entities[parent].id.as_str()))
            {
                moving.insert(entity.id.as_str());
            }
        }
        let mut placements = Vec::new();
        let mut static_bounds = Bounds::empty();
        for pick in &self.picks {
            if geometry
                .name(pick.entity)
                .is_some_and(|name| moving.contains(name))
            {
                placements.push(Placement {
                    entity: pick.entity,
                    slot: pick.slot,
                    geometry_center: pick.geometry_center,
                    sway_extent: pick.sway_extent,
                });
            } else {
                let [x, y, z, half] = self.instances.as_slice()[pick.slot].center_half_size;
                static_bounds
                    .include_instance(Vec3::new(x, y, z), Vec3::splat(half) + pick.sway_extent)?;
            }
        }
        if placements.is_empty() {
            return Ok(());
        }
        placements.sort_unstable_by_key(|placement| placement.slot);
        let rest = self
            .wind
            .with_runtime_slots(placements.iter().map(|placement| placement.slot).collect())?;
        self.instances = rest.clone();
        self.wind.rest = rest;
        let previous = placements
            .iter()
            .map(|placement| {
                let [x, y, z, _] = self.instances.as_slice()[placement.slot].center_half_size;
                Some(Vec3::new(x, y, z))
            })
            .collect();
        let count = placements.len();
        self.runtime_motion = Some(RuntimeMotion {
            previous,
            samples: Vec::with_capacity(count),
            inactive: Vec::with_capacity(count),
            placements,
            static_bounds,
        });
        Ok(())
    }

    pub(in crate::presenter) fn sample_indexed_motion(
        &mut self,
        runtime: &Runtime,
        elapsed: Duration,
    ) -> Result<bool> {
        let Some(motion) = &mut self.runtime_motion else {
            self.sample_wind(elapsed)?;
            return Ok(false);
        };
        motion.samples.clear();
        motion
            .samples
            .extend(motion.placements.iter().map(|placement| {
                runtime
                    .extracted_visual_position(placement.entity)
                    .map(|position| position + placement.geometry_center)
            }));
        if motion.samples == motion.previous {
            self.sample_wind(elapsed)?;
            return Ok(false);
        }
        let rest = &self.wind.rest;
        let mut bounds = motion.static_bounds;
        motion.inactive.clear();
        let mut changed_poses = None;
        for (placement, center) in motion.placements.iter().zip(&motion.samples) {
            let Some(center) = *center else {
                motion.inactive.push(placement.slot);
                continue;
            };
            let previous = rest.as_slice()[placement.slot].center_half_size;
            let half = previous[3];
            bounds.include_instance(center, Vec3::splat(half) + placement.sway_extent)?;
            let next = center.extend(half).to_array();
            if next != previous {
                changed_poses.get_or_insert_with(|| rest.as_slice().to_vec())[placement.slot]
                    .center_half_size = next;
            }
        }
        let rest = match changed_poses {
            Some(poses) => rest.with_moved_rest_instances(poses)?,
            None => rest.clone(),
        };
        let rest = rest.with_inactive_slots(&motion.inactive)?;
        self.wind.replace_rest(rest, &mut self.instances, elapsed)?;
        std::mem::swap(&mut motion.samples, &mut motion.previous);
        let previous = std::mem::replace(&mut self.caster_bounds, [bounds.min, bounds.max]);
        Ok(self.caster_bounds != previous)
    }
}
