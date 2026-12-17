use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use super::VisibilityInstance;

#[cfg(target_arch = "x86_64")]
mod avx2;

#[cfg(test)]
mod tests;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct VisibilityView {
    clip: [[f32; 4]; 4],
    pub(super) planes: [[f32; 4]; 6],
    eye: [f32; 4],
}

impl VisibilityView {
    pub fn new(clip_from_world: [[f32; 4]; 4]) -> Result<Self> {
        Self::with_eye(clip_from_world, [0.0, 0.0, 1.0, 0.0])
    }

    pub fn with_eye(clip_from_world: [[f32; 4]; 4], eye: [f32; 4]) -> Result<Self> {
        let [x, y, z, w] = std::array::from_fn(|row| clip_from_world.map(|column| column[row]));
        let side = |row: [f32; 4], sign| std::array::from_fn(|i| w[i] + row[i] * sign);
        // The clip depth interval is [0, w] in both reverse-Z and forward-Z.
        let planes = [
            side(x, 1.),
            side(x, -1.),
            side(y, 1.),
            side(y, -1.),
            z,
            side(z, -1.),
        ];
        let view = Self {
            clip: clip_from_world,
            planes,
            eye,
        };
        view.validate()?;
        Ok(view)
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.clip
                .iter()
                .chain(&self.planes)
                .flatten()
                .chain(&self.eye)
                .all(|value| value.is_finite())
                && matches!(self.eye[3], 0.0 | 1.0),
            "nonfinite visibility transform"
        );
        Ok(())
    }

    pub fn clip_from_world(&self) -> &[[f32; 4]; 4] {
        &self.clip
    }

    pub fn eye(&self) -> &[f32; 4] {
        &self.eye
    }

    pub fn contains(&self, instance: &VisibilityInstance) -> bool {
        let [x, y, z, half_size] = instance.center_half_size;
        self.planes.iter().all(|&[a, b, c, d]| {
            let distance = a * x + b * y + c * z + d;
            let reach = half_size * (a.abs() + b.abs() + c.abs());
            distance + reach >= 0.0
        })
    }

    pub fn select(&self, instances: &[VisibilityInstance], visible: &mut Vec<u32>) {
        visible.clear();
        #[cfg(target_arch = "x86_64")]
        if instances.len() >= 64 && avx2::enabled() {
            unsafe { avx2::select(self, instances, visible) };
            return;
        }
        self.visit_scalar(instances, |slot| visible.push(slot as u32));
    }

    pub(super) fn select_patched(
        &self,
        base: &[VisibilityInstance],
        updates: &[(usize, VisibilityInstance)],
        visible: &mut Vec<u32>,
    ) {
        visible.clear();
        #[cfg(target_arch = "x86_64")]
        if base.len() >= 64 && avx2::enabled() {
            unsafe { avx2::select_patched(self, base, updates, visible) };
            return;
        }
        let mut start = 0;
        for &(slot, ref pose) in updates {
            self.visit_scalar(&base[start..slot], |i| visible.push((start + i) as u32));
            if self.contains(pose) {
                visible.push(slot as u32);
            }
            start = slot + 1;
        }
        self.visit_scalar(&base[start..], |i| visible.push((start + i) as u32));
    }

    pub fn select_instances(
        &self,
        instances: &[VisibilityInstance],
        visible: &mut Vec<VisibilityInstance>,
    ) {
        visible.clear();
        #[cfg(target_arch = "x86_64")]
        if instances.len() >= 64 && avx2::enabled() {
            unsafe { avx2::visit(self, instances, |slot| visible.push(instances[slot])) };
            return;
        }
        self.visit_scalar(instances, |slot| visible.push(instances[slot]));
    }

    fn visit_scalar(&self, instances: &[VisibilityInstance], mut emit: impl FnMut(usize)) {
        for (slot, instance) in instances.iter().enumerate() {
            if self.contains(instance) {
                emit(slot);
            }
        }
    }

    pub(super) fn transform(&self, [x, y, z]: [f32; 3]) -> [f32; 4] {
        let [a, b, c, d] = self.clip;
        std::array::from_fn(|i| a[i] * x + b[i] * y + c[i] * z + d[i])
    }
}
