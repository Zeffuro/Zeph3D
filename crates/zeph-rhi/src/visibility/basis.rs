use std::sync::Arc;

use anyhow::{Result, ensure};

use super::{ResidentVisibilityInstances, VisibilityInstance};

/// Maps one placement's normalized mesh coordinates to offsets from its world center.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisibilityBasis {
    columns: [[f32; 3]; 3],
    half: f32,
    divisor: f32,
}

impl VisibilityBasis {
    pub fn from_columns(columns: [[f32; 3]; 3]) -> Result<Self> {
        let [a, b, c] = columns.map(|column| column.map(f64::from));
        let determinant = a[0] * (b[1] * c[2] - b[2] * c[1])
            + a[1] * (b[2] * c[0] - b[0] * c[2])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        ensure!(
            determinant.is_finite() && determinant > 0.0,
            "visibility basis must be finite and preserve winding"
        );
        let extent = (0..3)
            .map(|axis| a[axis].abs() + b[axis].abs() + c[axis].abs())
            .fold(0.0, f64::max);
        let half = extent as f32;
        let half = if f64::from(half) < extent {
            half.next_up()
        } else {
            half
        };
        // The intermediate f32 sum in offset() can round above the exact row sum.
        let [a, b, c] = columns;
        let half = (0..3)
            .map(|axis| a[axis].abs() + b[axis].abs() + c[axis].abs())
            .fold(half, f32::max);
        ensure!(half.is_finite(), "visibility basis extent is not finite");
        let divisor = columns
            .iter()
            .flatten()
            .map(|value| value.abs())
            .fold(0.0, f32::max);
        Ok(Self {
            columns,
            half,
            divisor,
        })
    }

    pub fn columns(&self) -> [[f32; 3]; 3] {
        self.columns
    }

    pub fn vertex_columns(&self) -> [[f32; 4]; 3] {
        let [a, b, c] = self.columns;
        [
            [a[0], a[1], a[2], 1.0],
            [b[0], b[1], b[2], self.divisor],
            [c[0], c[1], c[2], 0.0],
        ]
    }

    pub fn half_extent(&self) -> f32 {
        self.half
    }

    pub fn offset(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let [a, b, c] = self.columns;
        std::array::from_fn(|axis| a[axis] * x + b[axis] * y + c[axis] * z)
    }

    pub(super) fn offset_f64(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [a, b, c] = self.columns.map(|column| column.map(f64::from));
        std::array::from_fn(|axis| a[axis] * x + b[axis] * y + c[axis] * z)
    }

    pub fn normal(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let [a, b, c] = self.columns.map(|column| column.map(f64::from));
        let cross = |a: [f64; 3], b: [f64; 3]| {
            std::array::from_fn::<_, 3, _>(|i| {
                let j = (i + 1) % 3;
                let k = (i + 2) % 3;
                a[j] * b[k] - a[k] * b[j]
            })
        };
        let [a, b, c] = [cross(b, c), cross(c, a), cross(a, b)];
        let direction: [f64; 3] = std::array::from_fn(|i| {
            a[i] * f64::from(x) + b[i] * f64::from(y) + c[i] * f64::from(z)
        });
        let length = direction
            .into_iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt();
        if length == 0.0 {
            return [0.0; 3];
        }
        direction.map(|value| (value / length) as f32)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VisibilityBasisUpdate {
    pub slot: usize,
    pub bounds: [f32; 4],
    pub basis: Option<VisibilityBasis>,
}

impl VisibilityInstance {
    pub fn world_position(&self, position: [f32; 3], basis: Option<&VisibilityBasis>) -> [f32; 3] {
        let [x, y, z, half] = self.center_half_size;
        let [dx, dy, dz] = basis.map_or_else(
            || position.map(|axis| axis * half),
            |basis| basis.offset(position),
        );
        [x + dx, y + dy, z + dz]
    }
}

impl ResidentVisibilityInstances {
    pub fn bases(&self) -> &[(usize, VisibilityBasis)] {
        self.bases.as_deref().unwrap_or_default()
    }

    pub fn basis(&self, slot: usize) -> Option<&VisibilityBasis> {
        let bases = self.bases();
        if bases.len() == self.len() {
            return bases.get(slot).map(|(_, basis)| basis);
        }
        let index = bases.binary_search_by_key(&slot, |(slot, _)| *slot).ok()?;
        Some(&bases[index].1)
    }

    pub fn same_bases(&self, other: &Self) -> bool {
        match (&self.bases, &other.bases) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    pub fn basis_vertex_columns(&self, slot: usize) -> [[f32; 4]; 3] {
        let Some(basis) = self.basis(slot) else {
            return [[0.0; 4]; 3];
        };
        let mut columns = basis.vertex_columns();
        columns[0][3] = (slot + 1) as f32;
        columns
    }

    /// Replace or remove the basis of sorted moving slots with their new culling bounds.
    pub fn with_rest_basis_updates(&self, updates: &[VisibilityBasisUpdate]) -> Result<Self> {
        if updates.is_empty() {
            return Ok(self.clone());
        }
        ensure!(
            self.translation().is_none()
                && !self.group_ends().is_empty()
                && updates.is_sorted_by(|a, b| a.slot < b.slot)
                && self
                    .motion_partition()
                    .is_some_and(|partition| updates.iter().all(|update| {
                        update.slot < self.len() && partition.is_moving(update.slot)
                    })),
            "basis updates require sorted, distinct moving authored slots"
        );
        let mut next = self.clone();
        let mut stored = self.bases().iter().copied().peekable();
        let mut bases = Vec::with_capacity(stored.len() + updates.len());
        let mut bounds = Vec::with_capacity(updates.len());
        for &VisibilityBasisUpdate {
            slot,
            bounds: pose,
            basis,
        } in updates
        {
            while stored.peek().is_some_and(|&(before, _)| before < slot) {
                bases.push(stored.next().unwrap());
            }
            if stored.peek().is_some_and(|&(before, _)| before == slot) {
                stored.next();
            }
            if let Some(basis) = basis {
                bases.push((slot, basis));
            }
            bounds.push((slot, pose));
        }
        bases.extend(stored);
        if bases.as_slice() != self.bases() {
            next.bases = (!bases.is_empty()).then(|| Arc::from(bases));
        }
        next.with_rest_pose_updates(&bounds)
    }

    pub(super) fn validate_basis_bounds(&self, slot: usize, bounds: [f32; 4]) -> Result<()> {
        let half = bounds[3];
        ensure!(
            self.basis(slot).is_none_or(|basis| {
                half >= basis.half_extent()
                    && bounds[..3]
                        .iter()
                        .all(|center| (center + half).is_finite() && (center - half).is_finite())
            }),
            "visibility bounds do not contain the instance basis"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
