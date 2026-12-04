use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::super::EntityPropertyEdit;
use crate::{
    BehaviorStateMachine,
    components::{
        ANIMATION_STATE_MACHINE_ID, BEHAVIOR_STATE_MACHINE_ID, BONE_TRIGGER_3D_ID,
        BOX_TRIGGER_3D_ID, BoneTrigger3d, BoxTrigger3d, ComponentRecord, PROJECT_SHADER_ID,
        SPRITE_ANIMATION_ID,
    },
};

pub(super) const FIELD: &str = "definition";

#[derive(Clone, Copy)]
pub(super) enum Definition {
    AnimationMachine,
    BehaviorMachine,
    SpriteAnimation,
    SurfaceShader,
    BoxTrigger,
    BoneTrigger,
}

impl Definition {
    pub(super) fn for_component(id: &str) -> Option<Self> {
        Some(match id {
            ANIMATION_STATE_MACHINE_ID => Self::AnimationMachine,
            BEHAVIOR_STATE_MACHINE_ID => Self::BehaviorMachine,
            SPRITE_ANIMATION_ID => Self::SpriteAnimation,
            PROJECT_SHADER_ID => Self::SurfaceShader,
            BOX_TRIGGER_3D_ID => Self::BoxTrigger,
            BONE_TRIGGER_3D_ID => Self::BoneTrigger,
            _ => return None,
        })
    }

    pub(super) fn schema(self) -> Value {
        let value_type = match self {
            Self::AnimationMachine => "animation_state_machine_or_graph_binding",
            Self::BehaviorMachine => "behavior_state_machine_or_graph_binding",
            Self::SpriteAnimation => "sprite_animation",
            Self::SurfaceShader => "project_shader_binding",
            Self::BoxTrigger => "box_trigger_3d",
            Self::BoneTrigger => "bone_trigger_3d",
        };
        let default = match self {
            Self::BehaviorMachine => json!(BehaviorStateMachine::default()),
            Self::BoxTrigger => json!(BoxTrigger3d::default()),
            Self::BoneTrigger => json!(BoneTrigger3d::default()),
            _ => Value::Null,
        };
        json!({
            "id": FIELD, "label": "Definition",
            "kind": {"type": "object", "value_type": value_type},
            "default": default,
            "reset": if self.requires_definition() { "remove_component" } else { "restore_default" },
            "runtime": {"read": false, "write": false},
        })
    }

    pub(super) fn requires_definition(self) -> bool {
        matches!(
            self,
            Self::AnimationMachine | Self::SpriteAnimation | Self::SurfaceShader
        )
    }

    pub(super) fn edit(self, value: Value, attaching: bool) -> Result<EntityPropertyEdit> {
        ensure!(
            !attaching || !value.is_null() || !self.requires_definition(),
            "an attached component needs a definition"
        );
        let is_binding = value.get("graph").is_some();
        let edit = match self {
            Self::AnimationMachine if is_binding => EntityPropertyEdit::AnimationGraphBinding {
                value: serde_json::from_value(value)?,
            },
            Self::AnimationMachine => EntityPropertyEdit::AnimationStateMachine {
                value: serde_json::from_value(value)?,
            },
            Self::BehaviorMachine if is_binding => EntityPropertyEdit::BehaviorGraphBinding {
                value: serde_json::from_value(value)?,
            },
            Self::BehaviorMachine => EntityPropertyEdit::BehaviorStateMachine {
                value: Some(serde_json::from_value::<Option<_>>(value)?.unwrap_or_default()),
            },
            Self::SpriteAnimation => EntityPropertyEdit::SpriteAnimation {
                value: serde_json::from_value(value)?,
            },
            Self::SurfaceShader => EntityPropertyEdit::ProjectShader {
                value: serde_json::from_value(value)?,
            },
            Self::BoxTrigger => EntityPropertyEdit::BoxTrigger3d {
                value: serde_json::from_value::<Option<_>>(value)?.unwrap_or_default(),
            },
            Self::BoneTrigger => EntityPropertyEdit::BoneTrigger3d {
                value: serde_json::from_value::<Option<_>>(value)?.unwrap_or_default(),
            },
        };
        Ok(edit)
    }
}

pub(super) fn validate_target(component: Option<&ComponentRecord>, attaching: bool) -> Result<()> {
    let Some(record) = component else {
        ensure!(attaching, "component is absent");
        return Ok(());
    };
    record
        .descriptor()
        .context("component schema is unavailable")?;
    Ok(())
}
