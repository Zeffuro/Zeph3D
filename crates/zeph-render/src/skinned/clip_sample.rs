use zeph_asset::SkinAsset;

use super::{SkinSample, locomotion_overlay};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SkinClipSample {
    pub clip: usize,
    pub seconds: f32,
}

impl SkinSample {
    pub(crate) fn dominant_clip(self, asset: &SkinAsset) -> SkinClipSample {
        let (clip, seconds, looping) = match self {
            Self::Playback(playback, seconds) => {
                let clip = playback
                    .blend_to
                    .filter(|_| playback.blend_weight >= 0.5)
                    .unwrap_or(playback.clip);
                let clip = usize::from(clip);
                let seconds = playback.clip_seconds(seconds, asset.clips()[clip].duration);
                (clip, seconds, false)
            }
            Self::Machine(pose, _) => {
                let clip = pose
                    .previous
                    .filter(|_| pose.weight < 0.5)
                    .unwrap_or(pose.current);
                (
                    clip.clip,
                    clip.seconds,
                    pose.previous.is_none() && clip.looping,
                )
            }
            Self::Locomotion(pose, _) => {
                let overlay = locomotion_overlay(pose);
                let ground = 1.0 - overlay.as_ref().map_or(0.0, |overlay| overlay.weight);
                let base = [
                    (
                        (pose.idle, pose.idle_seconds, true),
                        (1.0 - pose.walk_weight) * ground,
                    ),
                    (
                        (pose.walk, pose.walk_seconds, true),
                        pose.walk_weight * ground,
                    ),
                ];
                base.into_iter()
                    .chain(overlay.into_iter().flat_map(|overlay| {
                        [
                            (overlay.clips[0], (1.0 - overlay.blend) * overlay.weight),
                            (overlay.clips[1], overlay.blend * overlay.weight),
                        ]
                    }))
                    .max_by(|(_, a), (_, b)| a.total_cmp(b))
                    .expect("locomotion always has ground clips")
                    .0
            }
            Self::InPlace { clip, seconds, .. } => (usize::from(clip), seconds, false),
        };
        let duration = asset.clips()[clip].duration;
        let seconds = if looping {
            let wrapped = seconds.rem_euclid(duration);
            if wrapped < duration { wrapped } else { 0.0 }
        } else {
            seconds.clamp(0.0, duration)
        };
        SkinClipSample { clip, seconds }
    }
}
