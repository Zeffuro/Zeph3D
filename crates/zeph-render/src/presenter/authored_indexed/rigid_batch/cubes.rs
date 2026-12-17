use std::collections::HashMap;

use glam::{Mat3, Vec3};
use zeph_rhi::VisibilityBasis;
use zeph_scene::{DrawInstance, EntityId, Visual};

use super::{super::Basis, MIN_BASES, Pose, RigidBatching, basis_key};

struct Group {
    rank: usize,
    basis: VisibilityBasis,
}

pub(super) struct Plan {
    groups: HashMap<[u32; 9], Group>,
    cursors: Vec<usize>,
    pub(super) len: usize,
}

impl Plan {
    pub(super) fn new(
        mode: RigidBatching,
        instances: &[DrawInstance],
        mut fixed: impl FnMut(EntityId) -> bool,
    ) -> Option<Self> {
        let cube = |draw: &DrawInstance| matches!(draw.visual, Visual::Cube);
        let start = instances.iter().position(cube)?;
        let end = instances.iter().rposition(cube)?;
        let span = &instances[start..=end];
        if span.len() < MIN_BASES {
            return None;
        }
        let mut keys = HashMap::new();
        let mut counts = Vec::new();

        for draw in span {
            if !cube(draw) {
                if mode == RigidBatching::Adjacent {
                    return None;
                }
                continue;
            }
            if !fixed(draw.entity) {
                return None;
            }
            let linear = Mat3::from_mat4(draw.transform);
            let key = basis_key(linear);
            let group = if let Some(entry) = keys.get(&key) {
                entry
            } else {
                Basis::new(linear).ok()?;
                let unit = linear
                    / linear
                        .to_cols_array()
                        .into_iter()
                        .map(f32::abs)
                        .fold(0.0, f32::max);
                // Avoid unstable cofactors in the single-precision normal stream.
                if unit.determinant() < 1.0 / 1024.0 {
                    return None;
                }
                let basis = VisibilityBasis::from_columns(linear.to_cols_array_2d()).ok()?;
                let rank = counts.len();
                counts.push(0usize);
                keys.entry(key).or_insert(Group { rank, basis })
            };
            counts[group.rank] += 1;
        }
        if keys.len() < MIN_BASES {
            return None;
        }
        // The unbatched builder emits all translations of each basis in first-seen order.
        let mut next = 0;
        for count in &mut counts {
            let len = *count;
            *count = next;
            next += len;
        }
        Some(Self {
            len: next,
            groups: keys,
            cursors: counts,
        })
    }

    pub(super) fn place(&mut self, model: glam::Mat4) -> Pose {
        let group = &self.groups[&basis_key(Mat3::from_mat4(model))];
        let cursor = &mut self.cursors[group.rank];
        let slot = *cursor;
        *cursor += 1;
        Pose {
            baked: Mat3::IDENTITY,
            center: Vec3::ZERO,
            half: group.basis.half_extent(),
            basis: group.basis,
            slot: Some(slot),
        }
    }
}
