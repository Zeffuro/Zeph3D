use std::collections::{HashMap, HashSet};

use anyhow::Result;
use glam::{Mat3, Mat4, Vec3};
use zeph_rhi::{
    AlphaMode, ResidentVisibilityInstances, VisibilityBasis, VisibilityBasisUpdate,
    VisibilityInstance,
};
use zeph_scene::{DrawInstance, EntityId, Visual};

use super::{
    Foliage, GeometryReuse, Group, Project, Shape, SurfaceMaterial, Sway, basis_key,
    reuse::GroupKey,
};
use crate::RigidBatching;

mod cubes;

const MIN_BASES: usize = 32;

#[derive(Default)]
pub(super) struct Batch {
    mode: RigidBatching,
    shapes: HashMap<Shape, Option<(Mat3, usize)>>,
    repeated: HashSet<GroupKey>,
    updates: Vec<(usize, VisibilityBasisUpdate)>,
    cubes: Option<cubes::Plan>,
}

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub(super) baked: Mat3,
    pub(super) center: Vec3,
    pub(super) half: f32,
    basis: VisibilityBasis,
    slot: Option<usize>,
}

impl Batch {
    pub(super) fn new(
        reuse: &GeometryReuse<'_>,
        project: &Project,
        materials: &[SurfaceMaterial],
        instances: &[DrawInstance],
    ) -> Self {
        let GeometryReuse::BatchRigid(mode) = *reuse else {
            return Self::default();
        };
        if mode == RigidBatching::Disabled || instances.len() < MIN_BASES {
            return Self::default();
        }
        let mut repeated = HashSet::new();
        let mut variants = HashMap::<Shape, HashSet<_>>::new();
        for instance in instances {
            if let Ok(shape @ Shape::Mesh { .. }) = Shape::try_from(instance.visual) {
                let keys = variants.entry(shape).or_default();
                if mode == RigidBatching::Adjacent || keys.len() < MIN_BASES {
                    let key = basis_key(Mat3::from_mat4(instance.transform));
                    if !keys.insert(key) && mode == RigidBatching::Adjacent {
                        repeated.insert((shape, key));
                    }
                }
            }
        }
        let shapes = variants
            .into_iter()
            .filter(|(shape, keys)| {
                keys.len() >= MIN_BASES && compatible(*shape, project, materials)
            })
            .map(|(shape, _)| (shape, None))
            .collect();
        Self {
            mode,
            shapes,
            repeated,
            updates: Vec::new(),
            cubes: None,
        }
    }

    pub(super) fn plan_cubes<F: FnMut(EntityId) -> (bool, Foliage)>(
        &mut self,
        instances: &[DrawInstance],
        mut motion: F,
    ) -> impl FnMut(&DrawInstance) -> (bool, Foliage) + use<F> {
        let mut inspected = Vec::new();
        if self.mode != RigidBatching::Disabled {
            self.cubes = cubes::Plan::new(self.mode, instances, |id| {
                let state = motion(id);
                inspected.push(state);
                matches!(state, (false, (None, None)))
            });
        }
        let mut cached = inspected.into_iter();
        move |draw| {
            if matches!(draw.visual, Visual::Cube)
                && let Some(state) = cached.next()
            {
                return state;
            }
            motion(draw.entity)
        }
    }

    pub(super) fn remember(&mut self, shape: Shape, linear: Mat3, group: usize) {
        if let Some(first) = self.shapes.get_mut(&shape)
            && (first.is_none() || self.mode == RigidBatching::Adjacent)
            && !self.repeated.contains(&(shape, basis_key(linear)))
            && supported(linear)
        {
            *first = Some((linear, group));
        }
    }

    pub(super) fn place(&mut self, shape: Shape, model: Mat4, groups: &[Group]) -> Option<Pose> {
        if shape == Shape::Cube {
            return Some(self.cubes.as_mut()?.place(model));
        }
        let &(baked, group) = self.shapes.get(&shape)?.as_ref()?;
        let linear = Mat3::from_mat4(model);
        // An exact key draws all its translations together, even across intervening groups.
        if self.mode == RigidBatching::Adjacent
            && (group + 1 != groups.len() || self.repeated.contains(&(shape, basis_key(linear))))
        {
            return None;
        }
        if linear == baked || !supported(linear) {
            return None;
        }
        let geometry = &groups[group];
        let delta = linear.as_dmat3() * baked.as_dmat3().inverse();
        let basis = VisibilityBasis::from_columns(
            (delta * f64::from(geometry.half_size))
                .as_mat3()
                .to_cols_array_2d(),
        )
        .ok()?;
        let center = (delta * geometry.center.as_dvec3()).as_vec3();
        let half = basis.half_extent();
        let world = model.w_axis.truncate() + center;
        if !(world.abs() + Vec3::splat(half)).is_finite() {
            return None;
        }
        Some(Pose {
            baked,
            center,
            half,
            basis,
            slot: None,
        })
    }

    pub(super) fn insert(
        &mut self,
        geometry: &mut Group,
        group: usize,
        placement: VisibilityInstance,
        pose: Option<Pose>,
    ) -> usize {
        let slot = if let Some(slot) = pose.and_then(|p| p.slot) {
            if geometry.instances.is_empty() {
                geometry
                    .instances
                    .resize(self.cubes.as_ref().unwrap().len, placement);
            }
            geometry.instances[slot] = placement;
            slot
        } else {
            geometry.instances.push(placement);
            geometry.instances.len() - 1
        };
        if let Some(pose) = pose {
            self.updates.push((
                group,
                VisibilityBasisUpdate {
                    slot,
                    bounds: placement.center_half_size,
                    basis: Some(pose.basis),
                },
            ));
        }
        slot
    }

    pub(super) fn finish(
        self,
        groups: Vec<Vec<VisibilityInstance>>,
        starts: &[usize],
        wind: &[(usize, Sway)],
    ) -> Result<ResidentVisibilityInstances> {
        if groups.is_empty() {
            return Ok(ResidentVisibilityInstances::empty_authored());
        }
        if self.updates.is_empty() && wind.is_empty() {
            return ResidentVisibilityInstances::new_authored_groups(groups);
        }
        let mut updates = self
            .updates
            .into_iter()
            .map(|(group, mut pose)| {
                pose.slot += starts[group];
                pose
            })
            .collect::<Vec<_>>();
        updates.sort_unstable_by_key(|pose| pose.slot);
        let moving = wind
            .iter()
            .map(|&(slot, _)| slot)
            .chain(updates.iter().map(|pose| pose.slot));
        ResidentVisibilityInstances::new_partitioned_authored_groups(groups, moving)?
            .with_rest_basis_updates(&updates)
    }
}

fn compatible(shape: Shape, project: &Project, materials: &[SurfaceMaterial]) -> bool {
    let Shape::Mesh {
        index,
        authored_material,
    } = shape
    else {
        return false;
    };
    let Some(mesh) = project.meshes.get(index as usize) else {
        return false;
    };
    mesh.primitives().len() == 1
        && match authored_material {
            Some(slot) => materials
                .get(slot as usize)
                .is_some_and(|surface| surface.definition.alpha_mode != AlphaMode::Blend),
            None => mesh.imported_materials().is_none_or(|materials| {
                crate::material_library::imported_blend_draws(materials) == 0
            }),
        }
}

fn supported(linear: Mat3) -> bool {
    let scale = linear
        .x_axis
        .length()
        .max(linear.y_axis.length())
        .max(linear.z_axis.length());
    let determinant = linear.determinant();
    determinant.is_finite() && determinant > 0.0 && determinant > 0.125 * scale.powi(3)
}
