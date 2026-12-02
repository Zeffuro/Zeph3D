use std::collections::HashMap;

use anyhow::{Context, Result, ensure};

use super::{AnimationClip, MAX_CLIPS, SkinAsset, valid_clip_name, validate_transform_ranges};

impl SkinAsset {
    pub const BOUND_CLIP_PROVENANCE_PREFIX: &str = "source/bound-clips/";

    pub fn with_appended_clips(
        mut self,
        clips: impl IntoIterator<Item = (String, AnimationClip)>,
    ) -> Result<Self> {
        let names = self.clip_names.as_mut().context(
            "The target has no named clips. Import a character with a named skeleton first.",
        )?;
        let original_count = names.len();
        let mut by_name = HashMap::with_capacity(original_count);
        for (index, name) in names.iter().enumerate() {
            ensure!(
                by_name.insert(name.clone(), index).is_none(),
                "The target has more than one clip named {name:?}. Give its clips unique names."
            );
        }
        for (name, clip) in clips {
            ensure!(
                valid_clip_name(&name),
                "External clips require nonblank display names of at most 255 bytes"
            );
            clip.validate(self.joints.len())
                .with_context(|| format!("external clip {name:?}"))?;
            if let Some(&index) = by_name.get(&name) {
                ensure!(
                    same_clip(&self.clips[index], &clip),
                    "Clip {name:?} already exists with different animation. Rename it in the donor file or use a different donor."
                );
                continue;
            }
            ensure!(
                names.len() < MAX_CLIPS,
                "Too many clips after binding (maximum {MAX_CLIPS})"
            );
            by_name.insert(name.clone(), names.len());
            names.push(name);
            self.clips.push(clip);
        }
        ensure!(
            names.len() > original_count,
            "The donor contains no new clips for this character. Choose a file with additional named clips."
        );
        validate_transform_ranges(&self.joints, &self.clips)?;
        let core_bytes = self.encoded_core_size()?;
        if let Some(surfaces) = &self.surfaces {
            surfaces.validate(self.vertices.len(), &self.indices, core_bytes)?;
        }
        Ok(self)
    }
}

fn same_clip(left: &AnimationClip, right: &AnimationClip) -> bool {
    left.duration == right.duration
        && left.tracks.len() == right.tracks.len()
        && left.tracks.iter().zip(&right.tracks).all(|(left, right)| {
            left.len() == right.len()
                && left.iter().zip(right).all(|(left, right)| {
                    left.time == right.time
                        && left.transform.translation == right.transform.translation
                        && left.transform.scale == right.transform.scale
                        && (left.transform.rotation == right.transform.rotation
                            || left.transform.rotation == right.transform.rotation.map(|v| -v))
                })
        })
}
