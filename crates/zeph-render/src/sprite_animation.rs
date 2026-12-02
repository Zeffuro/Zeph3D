use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, MAX_TEXTURE_DIMENSION};

use crate::{Entity, EntityVisual};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SpriteAnimation {
    pub initial: String,
    pub clips: Vec<SpriteAnimationClip>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SpriteAnimationClip {
    pub name: String,
    pub fps: f32,
    pub frames: Vec<SpriteAnimationFrame>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum SpriteAnimationFrame {
    /// [x, y, width, height] in pixels from the Sprite texture's top left.
    Atlas([u32; 4]),
    Image {
        texture: AssetId,
    },
}

impl SpriteAnimationClip {
    pub fn duration(&self) -> f32 {
        self.frames.len() as f32 / self.fps
    }
}

impl SpriteAnimation {
    pub fn image_textures(&self) -> impl Iterator<Item = &AssetId> {
        self.clips
            .iter()
            .flat_map(|clip| &clip.frames)
            .filter_map(|frame| match frame {
                SpriteAnimationFrame::Image { texture } => Some(texture),
                SpriteAnimationFrame::Atlas(_) => None,
            })
    }

    pub fn validate(&self) -> Result<()> {
        let mut names = HashSet::new();
        for clip in &self.clips {
            let name = clip.name.as_str();
            ensure!(
                !name.trim().is_empty() && name.len() <= 255 && !name.chars().any(char::is_control),
                "sprite clip names must be nonblank, at most 255 bytes and contain no control characters"
            );
            ensure!(names.insert(name), "duplicate sprite clip {name:?}");
            ensure!(
                clip.fps.is_finite() && clip.fps > 0.0,
                "sprite clip {name:?} FPS must be finite and positive"
            );
            ensure!(
                !clip.frames.is_empty(),
                "sprite clip {name:?} requires frames"
            );
            ensure!(
                clip.duration().is_finite(),
                "sprite clip {name:?} duration must be finite"
            );
        }
        ensure!(
            names.contains(self.initial.as_str()),
            "initial sprite clip {:?} is missing",
            self.initial
        );
        self.validate_texture([MAX_TEXTURE_DIMENSION; 2])
    }

    pub fn validate_texture(&self, [width, height]: [u32; 2]) -> Result<()> {
        for clip in &self.clips {
            for (index, frame) in clip.frames.iter().enumerate() {
                let SpriteAnimationFrame::Atlas([x, y, w, h]) = *frame else {
                    continue;
                };
                ensure!(
                    w > 0
                        && h > 0
                        && x.checked_add(w).is_some_and(|right| right <= width)
                        && y.checked_add(h).is_some_and(|bottom| bottom <= height),
                    "sprite clip {:?} frame {} [{x}, {y}, {w}, {h}] must have positive size and fit the {width}x{height} texture",
                    clip.name,
                    index + 1
                );
            }
        }
        Ok(())
    }
}

impl Entity {
    pub(crate) fn validate_animation_owner(&self) -> Result<()> {
        let local_visual = self.components.shared_visual_source().is_none()
            && self.components.shared_visual_override().is_none();
        let animation = self.components.sprite_animation();
        if animation.is_some() {
            ensure!(
                local_visual && self.sprite_texture().is_some(),
                "sprite animation on {:?} needs its own Sprite visual",
                self.id
            );
        }
        if self.components.has_animation_state_machine() {
            ensure!(
                local_visual
                    && (animation.is_some()
                        || matches!(&self.visual, Some(EntityVisual::Skinned { markers, .. }) if markers.is_empty())),
                "animation state machine on {:?} needs its own skinned visual without animation markers or a Sprite with Sprite Animation",
                self.id
            );
        }
        if let Some(machine) = self.components.animation_state_machine() {
            self.validate_sprite_machine(machine)?;
        }
        Ok(())
    }

    pub(crate) fn validate_sprite_machine(
        &self,
        machine: &crate::AnimationStateMachine,
    ) -> Result<()> {
        if let Some(animation) = self.components.sprite_animation() {
            for state in &machine.states {
                ensure!(
                    animation.clips.iter().any(|clip| clip.name == state.clip),
                    "animation state {:?} on {:?} references missing sprite clip {:?}",
                    state.name,
                    self.id,
                    state.clip
                );
            }
            ensure!(
                machine
                    .transitions
                    .iter()
                    .all(|transition| transition.blend_seconds == 0.0),
                "sprite animation state machine on {:?} requires zero blend durations",
                self.id
            );
        }
        Ok(())
    }

    pub(crate) fn validate_sprite_animation_texture(
        &self,
        mut texture_dimensions: impl FnMut(&AssetId) -> Option<[u32; 2]>,
        require_texture: bool,
    ) -> Result<()> {
        if let Some(animation) = self.components.sprite_animation()
            && let Some(id) = self.sprite_texture()
        {
            if let Some(dimensions) = texture_dimensions(id) {
                animation.validate_texture(dimensions).with_context(|| {
                    format!("sprite animation on {:?} uses texture {id}", self.id)
                })?;
            } else {
                ensure!(
                    !require_texture,
                    "missing sprite animation texture {id} for {:?}",
                    self.id
                );
            }
            if require_texture {
                for texture in animation.image_textures() {
                    ensure!(
                        texture_dimensions(texture).is_some(),
                        "missing sprite frame texture {texture} for {:?}",
                        self.id
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn sprite_animation_controller_lookup_requires_a_resolved_mover() -> Result<()> {
    use serde_json::json;

    let scene: crate::EntityScene = serde_json::from_value(json!({"entities":[
        {"id":"actor", "name":"Actor", "components":[
            {"type":"zeph/character-body-2d", "version":1},
            {"type":"zeph/circle-collider-2d", "version":1},
            {"type":"zeph/top-down-movement", "version":1}
        ]},
        {"id":"pivot", "name":"Pivot", "parent":"actor"},
        {"id":"sprite", "name":"Sprite", "parent":"pivot"},
        {"id":"sensor", "name":"Sensor", "components":[
            {"type":"zeph/character-body-2d", "version":1},
            {"type":"zeph/circle-collider-2d", "version":1, "fields":{"sensor":true}},
            {"type":"zeph/top-down-movement", "version":1}
        ]},
        {"id":"sensor-sprite", "name":"Sprite", "parent":"sensor"}
    ]}))?;
    scene.validate()?;
    assert_eq!(scene.animation_2d_controller_for("sprite"), Some("actor"));
    assert_eq!(scene.animation_2d_controller_for("actor"), Some("actor"));
    assert_eq!(scene.animation_2d_controller_for("sensor-sprite"), None);
    assert_eq!(scene.animation_2d_controller_for("missing"), None);
    Ok(())
}
