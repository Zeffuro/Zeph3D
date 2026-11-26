use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, ensure};

use super::{ResidentVisibilityInstances, VisibilityInstance};

#[derive(Debug)]
pub(super) enum InstanceValues {
    Dense(Box<[VisibilityInstance]>),
    Translated(TranslatedValues),
}

impl InstanceValues {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Dense(values) => values.len(),
            Self::Translated(values) => values.source.base().len(),
        }
    }

    pub(super) fn as_slice(&self) -> &[VisibilityInstance] {
        match self {
            Self::Dense(values) => values,
            Self::Translated(values) => values.as_slice(),
        }
    }
}

#[derive(Debug)]
pub(super) struct TranslatedValues {
    pub(super) source: VisibilityTranslationSource,
    pub(super) displacement: [f32; 3],
    resolved: OnceLock<Box<[VisibilityInstance]>>,
}

impl TranslatedValues {
    fn as_slice(&self) -> &[VisibilityInstance] {
        let base = self.source.base().as_slice();
        if self.displacement == [0.0; 3] {
            return base;
        }
        self.resolved.get_or_init(|| {
            let negative = self.displacement.map(|axis| -axis);
            base.iter()
                .enumerate()
                .map(|(slot, &instance)| {
                    let mut moved = instance;
                    let offset =
                        if self.source.negative_words()[slot / 32] & (1 << (slot % 32)) != 0 {
                            negative
                        } else {
                            self.displacement
                        };
                    for (axis, delta) in moved.center_half_size.iter_mut().zip(offset) {
                        *axis += delta;
                    }
                    moved
                })
                .collect()
        })
    }
}

#[derive(Clone, Debug)]
pub struct VisibilityTranslationSource(Arc<TranslationSource>);

#[derive(Debug)]
struct TranslationSource {
    base: ResidentVisibilityInstances,
    negative_words: Box<[u32]>,
    bounds: [Option<[[f32; 3]; 2]>; 2],
}

impl VisibilityTranslationSource {
    /// Prepare two signed translation sets without changing resident source slots.
    pub fn new(
        base: &ResidentVisibilityInstances,
        negative_slots: impl IntoIterator<Item = bool>,
    ) -> Result<Self> {
        ensure!(
            base.has_motion_slots() && base.translation().is_none() && !base.has_camera_distances(),
            "translation source requires dense moving visibility instances"
        );
        let mut flags = negative_slots.into_iter();
        let mut negative_words = vec![0; base.len().div_ceil(32)];
        let mut bounds = [None; 2];
        for (slot, instance) in base.as_slice().iter().enumerate() {
            let negative = flags
                .next()
                .context("missing visibility translation slot sign")?;
            if negative {
                negative_words[slot / 32] |= 1 << (slot % 32);
            }
            let [x, y, z, _] = instance.center_half_size;
            let position = [x, y, z];
            let [min, max] = bounds[usize::from(negative)].get_or_insert([position; 2]);
            for (axis, value) in position.into_iter().enumerate() {
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
        ensure!(
            flags.next().is_none(),
            "extra visibility translation slot sign"
        );
        Ok(Self(Arc::new(TranslationSource {
            base: base.clone(),
            negative_words: negative_words.into_boxed_slice(),
            bounds,
        })))
    }

    pub fn base(&self) -> &ResidentVisibilityInstances {
        &self.0.base
    }

    pub fn negative_words(&self) -> &[u32] {
        &self.0.negative_words
    }

    pub fn same_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn translated(&self, displacement: [f32; 3]) -> Result<ResidentVisibilityInstances> {
        ensure!(
            displacement.iter().all(|axis| axis.is_finite()),
            "invalid visibility translation"
        );
        let offsets = [displacement, displacement.map(|axis| -axis)];
        for (bounds, offset) in self.0.bounds.iter().zip(offsets) {
            if let Some(bounds) = bounds {
                ensure!(
                    bounds.iter().all(|position| position
                        .iter()
                        .zip(offset)
                        .all(|(value, delta)| (value + delta).is_finite())),
                    "translated visibility bounds are not finite"
                );
            }
        }
        let base = self.base();
        Ok(ResidentVisibilityInstances {
            values: Arc::new(InstanceValues::Translated(TranslatedValues {
                source: self.clone(),
                displacement,
                resolved: OnceLock::new(),
            })),
            has_nonopaque: base.has_nonopaque,
            motion_slots: base.motion_slots.clone(),
            motion_partition: None,
            group_ends: base.group_ends.clone(),
            camera_distances: None,
            camera_distance_filter: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_at(x: f32, count: usize) -> ResidentVisibilityInstances {
        ResidentVisibilityInstances::new_moving(vec![
            VisibilityInstance {
                center_half_size: [x, 2.0, -3.0, 0.25],
                color: [0.2, 0.5, 0.8, 1.0],
            };
            count
        ])
        .unwrap()
    }

    #[test]
    fn signed_translation_resolves_only_when_cpu_positions_are_read() {
        let base = base_at(1.0, 34);
        let source =
            VisibilityTranslationSource::new(&base, (0..34).map(|i| i == 31 || i == 33)).unwrap();
        assert_eq!(source.negative_words(), &[1 << 31, 1 << 1]);
        let zero = source.translated([0.0; 3]).unwrap();
        assert_eq!(zero.as_slice().as_ptr(), base.as_slice().as_ptr());
        let moved = source.translated([0.5, 1.0, -2.0]).unwrap();
        let InstanceValues::Translated(recipe) = moved.values.as_ref() else {
            panic!("expected a deferred translation");
        };
        assert_eq!(moved.len(), 34);
        assert!(moved.same_motion_slots(&base));
        assert!(recipe.resolved.get().is_none());
        let poses = moved.as_slice();
        assert_eq!(poses[0].center_half_size, [1.5, 3.0, -5.0, 0.25]);
        assert_eq!(poses[31].center_half_size, [0.5, 1.0, -1.0, 0.25]);
        assert_eq!(poses[32].center_half_size, poses[0].center_half_size);
        assert_eq!(poses[33].center_half_size, poses[31].center_half_size);
        assert_eq!(poses[33].color, base.as_slice()[33].color);
        assert_eq!(poses.as_ptr(), moved.clone().as_slice().as_ptr());
        assert!(recipe.resolved.get().is_some());
    }

    #[test]
    fn signed_translation_rejects_bad_masks_and_nonfinite_results() {
        let base = base_at(f32::MAX, 1);
        assert!(VisibilityTranslationSource::new(&base, []).is_err());
        assert!(VisibilityTranslationSource::new(&base, [false, true]).is_err());
        let source = VisibilityTranslationSource::new(&base, [false]).unwrap();
        assert!(source.translated([f32::MAX, 0.0, 0.0]).is_err());
        assert!(source.translated([f32::NAN, 0.0, 0.0]).is_err());
        let moved = source.translated([-f32::MAX, 0.0, 0.0]).unwrap();
        assert_eq!(moved.as_slice()[0].center_half_size[0], 0.0);
        assert!(VisibilityTranslationSource::new(&moved, [true]).is_err());
        let source = VisibilityTranslationSource::new(&base, [true]).unwrap();
        assert!(source.translated([-f32::MAX, 0.0, 0.0]).is_err());
    }
}
