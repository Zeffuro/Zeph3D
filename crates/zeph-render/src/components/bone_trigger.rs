use std::sync::Arc;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeph_asset::{AssetId, SkinAsset};

use crate::{
    CharacterTriggerPhase, CollisionLayer, MAX_TRIGGER_CONNECTIONS, TriggerConnection,
    scene_physics::layer_mask,
};

use super::{
    BOX_COLLIDER_2D_ID, BOX_COLLIDER_3D_ID, BOX_TRIGGER_3D_ID, CHARACTER_BODY_2D_ID,
    CHARACTER_MOTOR_3D_ID, CIRCLE_COLLIDER_2D_ID, ComponentDescriptor, ComponentSet,
    DecodedComponent, RIGID_BODY_2D_ID, RIGID_BODY_3D_ID, TOP_DOWN_MOVEMENT_ID,
};

pub const BONE_TRIGGER_3D_ID: &str = "zeph/bone-trigger-3d";

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BoneTrigger3d {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<BoneTriggerWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub membership: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<TriggerConnection>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BoneTriggerWindow {
    pub clip: String,
    pub start_seconds: f32,
    pub end_seconds: f32,
}

impl BoneTriggerWindow {
    pub fn resolve_clip(&self, skin: &SkinAsset) -> Option<usize> {
        if !self.valid_times() {
            return None;
        }
        let mut matches =
            (0..skin.clips().len()).filter(|&i| skin.clip_name(i) == Some(self.clip.as_str()));
        let index = matches.next()?;
        (matches.next().is_none() && self.end_seconds <= skin.clips()[index].duration)
            .then_some(index)
    }

    fn valid_times(&self) -> bool {
        self.start_seconds.is_finite()
            && self.end_seconds.is_finite()
            && self.start_seconds >= 0.0
            && self.start_seconds < self.end_seconds
    }
}

impl BoneTrigger3d {
    pub fn resolve_joint(&self, skin: &SkinAsset) -> Option<usize> {
        let name = self.joint.as_deref()?;
        let mut matches = (0..skin.joints().len()).filter(|&i| skin.joint_name(i) == Some(name));
        let index = matches.next()?;
        matches.next().is_none().then_some(index)
    }

    pub(crate) fn resolve_membership(&self, layers: &[CollisionLayer]) -> Result<u32> {
        layer_mask(self.membership.as_deref(), layers)
    }
}

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: BONE_TRIGGER_3D_ID,
    version: 1,
    label: "Bone Trigger 3D",
    fields: &[],
    decode,
    migrate_from: None,
};

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let trigger: BoneTrigger3d = serde_json::from_value(Value::Object(fields.clone()))?;
    ensure!(
        trigger
            .joint
            .as_ref()
            .is_none_or(|name| (1..=SkinAsset::MAX_JOINT_NAME_BYTES).contains(&name.len())),
        "Bone Trigger 3D joint name must contain 1 to {} bytes",
        SkinAsset::MAX_JOINT_NAME_BYTES
    );
    if let Some(window) = &trigger.window {
        ensure!(
            crate::animation_machine::valid_clip_name(&window.clip),
            "Bone Trigger 3D activation needs a valid clip name"
        );
        ensure!(
            window.valid_times(),
            "Bone Trigger 3D activation requires finite times with 0 <= start < end"
        );
    }
    ensure!(
        trigger.connections.len() <= MAX_TRIGGER_CONNECTIONS,
        "a trigger supports up to {MAX_TRIGGER_CONNECTIONS} connections"
    );
    ensure!(
        trigger
            .connections
            .iter()
            .all(|connection| connection.event != CharacterTriggerPhase::Interacted),
        "Bone Trigger 3D supports enter and exit connections"
    );
    Ok(DecodedComponent::BoneTrigger3d(Arc::new(trigger)))
}

impl ComponentSet {
    pub fn bone_trigger_3d(&self) -> Option<&BoneTrigger3d> {
        match &self.get(BONE_TRIGGER_3D_ID)?.decoded {
            DecodedComponent::BoneTrigger3d(trigger) => Some(trigger),
            _ => None,
        }
    }

    pub(crate) fn set_bone_trigger_3d(&mut self, trigger: &BoneTrigger3d) -> Result<()> {
        ensure!(
            self.bone_trigger_3d().is_some(),
            "add Bone Trigger 3D to this entity first"
        );
        self.set_typed_component(BONE_TRIGGER_3D_ID, Some(trigger))
    }

    pub fn bone_trigger_3d_conflict(&self, id: &str) -> Option<&'static str> {
        const EXCLUSIVE: [&str; 9] = [
            BOX_TRIGGER_3D_ID,
            BOX_COLLIDER_3D_ID,
            CHARACTER_MOTOR_3D_ID,
            RIGID_BODY_3D_ID,
            BOX_COLLIDER_2D_ID,
            CIRCLE_COLLIDER_2D_ID,
            CHARACTER_BODY_2D_ID,
            RIGID_BODY_2D_ID,
            TOP_DOWN_MOVEMENT_ID,
        ];
        ((id == BONE_TRIGGER_3D_ID && EXCLUSIVE.iter().any(|other| self.get(other).is_some()))
            || (self.bone_trigger_3d().is_some() && EXCLUSIVE.contains(&id)))
        .then_some("Use a separate entity for Bone Trigger 3D and other physics components.")
    }
}
