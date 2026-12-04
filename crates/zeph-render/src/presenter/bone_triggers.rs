use std::collections::HashMap;

use anyhow::Result;
use glam::{Mat3, Mat4, Quat, Vec3};
use zeph_asset::SkinPose;
use zeph_scene::{EntityId, Runtime};

use crate::{
    EntityScene, EntityWorldTransforms,
    camera::{ObstacleBox, ObstacleShape},
    character::CharacterScene,
    picking::AuthoredGeometry,
    skinned::SkinClipSample,
};

use super::{EntitySkins, SceneRenderer};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct BoneTriggerPoses {
    ids: HashMap<String, EntityId>,
    rigs: Vec<Rig>,
    boxes: Vec<(EntityId, ObstacleBox)>,
    guides: Vec<Guide>,
}

struct Rig {
    entity: EntityId,
    slot: u32,
    spawned: bool,
    pose: SkinPose,
    attachments: Vec<Attachment>,
    sample_clip: bool,
}

struct Attachment {
    entity: EntityId,
    joint: usize,
    window: Option<Window>,
}

#[derive(Clone, Copy)]
pub(crate) struct Window {
    pub clip: usize,
    pub start_seconds: f32,
    pub end_seconds: f32,
}

impl Window {
    fn is_active(&self, sample: Option<SkinClipSample>) -> bool {
        sample.is_some_and(|sample| {
            sample.clip == self.clip
                && (self.start_seconds..self.end_seconds).contains(&sample.seconds)
        })
    }
}

struct Guide {
    entity: EntityId,
    transforms: EntityWorldTransforms,
    bounds: ObstacleBox,
    active: bool,
}

impl BoneTriggerPoses {
    pub(super) fn prepare(
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
        skins: &EntitySkins,
    ) -> Option<Box<Self>> {
        let mut triggers = scene
            .entities
            .iter()
            .filter_map(|entity| {
                let trigger = entity.components.bone_trigger_3d()?;
                trigger.joint.as_ref()?;
                Some((entity, trigger))
            })
            .peekable();
        triggers.peek()?;
        let ids: HashMap<_, _> = geometry.entities().map(|(id, name)| (name, id)).collect();
        let mut rigs: Vec<Rig> = Vec::new();
        let mut slots = HashMap::new();
        let mut bound_ids = HashMap::new();
        for (entity, trigger) in triggers {
            let (Some(parent), Some(&id)) = (entity.parent.as_deref(), ids.get(entity.id.as_str()))
            else {
                continue;
            };
            let Some((slot, asset)) = skins.placed_skin(parent) else {
                continue;
            };
            let (Some(&rig_id), Some(joint)) = (ids.get(parent), trigger.resolve_joint(asset))
            else {
                continue;
            };
            let window = if let Some(window) = &trigger.window {
                let Some(clip) = window.resolve_clip(asset) else {
                    continue;
                };
                Some(Window {
                    clip,
                    start_seconds: window.start_seconds,
                    end_seconds: window.end_seconds,
                })
            } else {
                None
            };
            let index = *slots.entry(slot).or_insert_with(|| {
                rigs.push(Rig {
                    entity: rig_id,
                    slot,
                    spawned: false,
                    pose: SkinPose::with_capacity(asset.joints().len()),
                    attachments: Vec::new(),
                    sample_clip: false,
                });
                rigs.len() - 1
            });
            let rig = &mut rigs[index];
            rig.sample_clip |= window.is_some();
            rig.attachments.push(Attachment {
                entity: id,
                joint,
                window,
            });
            bound_ids.insert(entity.id.clone(), id);
        }
        let count = bound_ids.len();
        (count > 0).then(|| {
            Box::new(Self {
                ids: bound_ids,
                rigs,
                boxes: Vec::with_capacity(count),
                guides: Vec::with_capacity(count),
            })
        })
    }

    fn sample(
        &mut self,
        runtime: &Runtime,
        skins: &EntitySkins,
        character: Option<&CharacterScene>,
        cursor_seconds: f64,
    ) -> Result<()> {
        self.boxes.clear();
        self.guides.clear();
        let authored = skins.is_authored();
        let seconds = (
            runtime.with_render_world(|world| world.sample_seconds()),
            cursor_seconds,
        );
        for rig in &mut self.rigs {
            let Some(model) = runtime.extracted_visual_transform(rig.entity) else {
                continue;
            };
            let sample = skins.sample_joints(
                rig.slot,
                rig.spawned.then_some(rig.entity),
                seconds,
                character,
                &mut rig.pose,
                rig.sample_clip,
            )?;
            for attachment in &rig.attachments {
                let active = attachment
                    .window
                    .as_ref()
                    .is_none_or(|window| window.is_active(sample));
                if !authored && !active {
                    continue;
                }
                let entity = attachment.entity;
                if runtime.extracted_transform(entity).is_none() {
                    continue;
                }
                let (Some(joint), Some(local)) = (
                    rig.pose.joint_transform(attachment.joint),
                    runtime.extracted_local_transform(entity),
                ) else {
                    continue;
                };
                let parent = model * joint;
                let world = parent * local;
                let Some(bounds) = attached_box(world) else {
                    continue;
                };
                if authored {
                    self.guides.push(Guide {
                        entity,
                        transforms: EntityWorldTransforms { world, parent },
                        bounds,
                        active,
                    });
                } else {
                    self.boxes.push((entity, bounds));
                }
            }
        }
        Ok(())
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) struct SpawnedBoneTrigger {
    pub rig_member: usize,
    pub entity_member: usize,
    pub slot: u32,
    pub joint_count: usize,
    pub joint: usize,
    pub window: Option<Window>,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl BoneTriggerPoses {
    pub(crate) fn register_spawned(
        &mut self,
        entities: &[EntityId],
        attachments: &[SpawnedBoneTrigger],
    ) {
        for group in attachments.chunk_by(|a, b| a.rig_member == b.rig_member) {
            let rig = &group[0];
            self.rigs.push(Rig {
                entity: entities[rig.rig_member],
                slot: rig.slot,
                spawned: true,
                pose: SkinPose::with_capacity(rig.joint_count),
                sample_clip: group.iter().any(|entry| entry.window.is_some()),
                attachments: group
                    .iter()
                    .map(|entry| Attachment {
                        entity: entities[entry.entity_member],
                        joint: entry.joint,
                        window: entry.window,
                    })
                    .collect(),
            });
        }
    }

    pub(crate) fn retire_spawned(&mut self, entities: &[EntityId]) {
        self.rigs
            .retain(|rig| !rig.spawned || !entities.contains(&rig.entity));
    }
}

fn attached_box(model: Mat4) -> Option<ObstacleBox> {
    let x = model.x_axis.truncate().try_normalize()?;
    let z = x.cross(model.y_axis.truncate()).try_normalize()?;
    let rotation = Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z)).normalize();
    let bounds = ObstacleShape::HierarchyBox.at((model, rotation));
    (bounds.center.is_finite()
        && bounds.rotation.is_finite()
        && bounds.half_extents.is_finite()
        && bounds.half_extents.cmpgt(Vec3::ZERO).all())
    .then_some(bounds)
}

impl SceneRenderer {
    pub(super) fn sample_authored_bone_triggers(&mut self, time: f64) -> Result<()> {
        if self.entity_skins.is_authored()
            && let Some((triggers, runtime)) =
                self.bone_trigger_poses.as_mut().zip(self.runtime.as_ref())
        {
            triggers.sample(runtime, &self.entity_skins, self.character.as_deref(), time)?;
        }
        Ok(())
    }

    pub(super) fn update_bone_trigger_physics(&mut self) -> Result<()> {
        if let Some(mut triggers) = self.bone_trigger_poses.take() {
            // Physics and fixed gameplay both query the last completed animation pose.
            let result = triggers
                .sample(
                    self.runtime
                        .as_ref()
                        .expect("runtime for placed bone triggers"),
                    &self.entity_skins,
                    self.character.as_deref(),
                    0.0,
                )
                .and_then(|()| self.sync_bone_triggers(&triggers.boxes));
            self.bone_trigger_poses = Some(triggers);
            result?;
        }
        Ok(())
    }

    pub fn has_bone_trigger(&self, authored_id: &str) -> bool {
        self.bone_trigger_poses
            .as_ref()
            .is_some_and(|poses| poses.ids.contains_key(authored_id))
    }

    pub fn bone_trigger_transform(
        &self,
        authored_id: &str,
    ) -> Option<(EntityWorldTransforms, Quat)> {
        let poses = self.bone_trigger_poses.as_ref()?;
        let id = *poses.ids.get(authored_id)?;
        poses
            .guides
            .iter()
            .find(|guide| guide.entity == id)
            .map(|guide| (guide.transforms, guide.bounds.rotation))
    }

    pub fn bone_trigger_debug_transform(&self, authored_id: &str) -> Option<Mat4> {
        let (bounds, _) = self.bone_trigger_debug_bounds(authored_id)?;
        Some(Mat4::from_scale_rotation_translation(
            bounds.half_extents,
            bounds.rotation,
            bounds.center,
        ))
    }

    pub fn bone_trigger_debug_active(&self, authored_id: &str) -> Option<bool> {
        self.bone_trigger_debug_bounds(authored_id)
            .map(|(_, active)| active)
    }

    fn bone_trigger_debug_bounds(&self, authored_id: &str) -> Option<(&ObstacleBox, bool)> {
        let poses = self.bone_trigger_poses.as_ref()?;
        let id = *poses.ids.get(authored_id)?;
        if self.entity_skins.is_authored() {
            let guide = poses.guides.iter().find(|guide| guide.entity == id)?;
            Some((&guide.bounds, guide.active))
        } else {
            let (_, bounds) = poses.boxes.iter().find(|(target, _)| *target == id)?;
            Some((bounds, true))
        }
    }
}
