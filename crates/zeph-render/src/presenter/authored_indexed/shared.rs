use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
use glam::{Mat3, Mat4, Vec3};
use zeph_rhi::{ResidentVisibilityInstances, VisibilityBasis, VisibilityBasisUpdate};
use zeph_scene::{EntityId, Runtime};

use super::IndexedPick;

#[derive(Default)]
pub(super) struct SharedMotion {
    placements: Arc<HashMap<EntityId, Placement>>,
    pub(super) added: Vec<(usize, Vec3)>,
    pub(super) poses: Vec<VisibilityBasisUpdate>,
    visibility: Vec<(usize, bool)>,
}

pub(super) struct Placement {
    pub(super) slot: usize,
    pub(super) linear: Mat3,
    pub(super) center: Vec3,
    pub(super) half: f32,
    pub(super) sway: Vec3,
}

impl Placement {
    pub(super) fn pose(&self, model: Mat4) -> Result<VisibilityBasisUpdate> {
        let linear = Mat3::from_mat4(model);
        let translation = model.w_axis.truncate();
        let (center, half, basis) = if linear == self.linear {
            (translation + self.center, self.half, None)
        } else {
            let delta = linear.as_dmat3() * self.linear.as_dmat3().inverse();
            let basis = VisibilityBasis::from_columns(
                (delta * f64::from(self.half)).as_mat3().to_cols_array_2d(),
            )?;
            let center = (translation.as_dvec3() + delta * self.center.as_dvec3()).as_vec3();
            (center, basis.half_extent(), Some(basis))
        };
        let extent = Vec3::splat(half) + self.sway;
        ensure!(
            (center - extent).is_finite() && (center + extent).is_finite(),
            "nonfinite shared indexed placement bounds"
        );
        Ok(VisibilityBasisUpdate {
            slot: self.slot,
            bounds: center.extend(half).to_array(),
            basis,
        })
    }
}

impl SharedMotion {
    pub(super) fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    pub(super) fn insert(&mut self, pick: &IndexedPick, model: Mat4, half: f32) {
        Arc::get_mut(&mut self.placements)
            .expect("initial shared placements")
            .insert(
                pick.entity,
                Placement {
                    slot: pick.slot,
                    linear: Mat3::from_mat4(model),
                    center: pick.geometry_center,
                    half,
                    sway: pick.sway_extent,
                },
            );
    }

    pub(super) fn entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.placements.keys().copied()
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) fn constrain_script_edits(
        runtime: &mut Runtime,
        authored: Option<&Self>,
        prefabs: Option<&super::prefab::Placements>,
    ) {
        let authored = authored
            .filter(|motion| !motion.is_empty())
            .map(|motion| Arc::clone(&motion.placements));
        let prefabs = prefabs.map(|placements| Arc::clone(&placements.geometry));
        if authored.is_none() && prefabs.is_none() {
            return;
        }
        runtime.constrain_script_visual_transforms(move |entity, rest, model| {
            use anyhow::Context;
            if let Some((geometry, rest)) = prefabs.as_deref().zip(rest) {
                geometry
                    .check_transform(rest, model)
                    .context("script edit cannot retain the indexed prefab basis")?;
            } else if let Some(placement) = authored
                .as_deref()
                .and_then(|placements| placements.get(&entity))
            {
                placement
                    .pose(model)
                    .context("script edit cannot retain the shared indexed basis")?;
            }
            Ok(())
        });
    }

    pub(super) fn prepare(
        &mut self,
        runtime: &Runtime,
        changed: &HashSet<EntityId>,
        rest: &ResidentVisibilityInstances,
        runtime_slots: &[(usize, Vec3)],
        hidden: Option<&HashSet<EntityId>>,
    ) -> Result<()> {
        self.added.clear();
        self.poses.clear();
        self.visibility.clear();
        for entity in changed {
            let Some(placement) = self.placements.get(entity) else {
                continue;
            };
            let slot = placement.slot;
            let model = runtime
                .extracted_visual_transform(*entity)
                .filter(|_| hidden.is_none_or(|hidden| !hidden.contains(entity)));
            let active = rest.slot_active(slot);
            let visible = model.is_some();
            let pose = model
                .map(|model| {
                    placement.pose(model).or_else(|error| {
                        // A fixed edit can be renderable even if its interpolated basis loses precision.
                        if let Some(fixed) = runtime
                            .fixed_visual_transform(*entity)
                            .filter(|fixed| *fixed != model)
                        {
                            placement.pose(fixed)
                        } else {
                            Err(error)
                        }
                    })
                })
                .transpose()?
                .filter(|pose| {
                    pose.bounds != rest.instance(slot).center_half_size
                        || pose.basis.as_ref() != rest.basis(slot)
                });
            if active == visible && pose.is_none() {
                continue;
            }
            if runtime_slots
                .binary_search_by_key(&slot, |&(slot, _)| slot)
                .is_err()
            {
                self.added.push((slot, placement.sway));
            }
            if let Some(pose) = pose {
                self.poses.push(pose);
            }
            if active != visible {
                self.visibility.push((slot, visible));
            }
        }
        self.poses.sort_unstable_by_key(|pose| pose.slot);
        self.visibility.sort_unstable_by_key(|&(slot, _)| slot);
        Ok(())
    }

    pub(super) fn changed(&self) -> bool {
        !self.poses.is_empty() || !self.visibility.is_empty()
    }

    pub(super) fn active(&self, slot: usize, rest: &ResidentVisibilityInstances) -> bool {
        self.visibility
            .binary_search_by_key(&slot, |&(slot, _)| slot)
            .map_or_else(|_| rest.slot_active(slot), |index| self.visibility[index].1)
    }
}
