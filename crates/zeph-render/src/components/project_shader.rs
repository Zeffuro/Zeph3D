use std::sync::Arc;

use anyhow::Result;
use serde_json::{Map, Value};

use crate::project_shaders::Binding;

use super::{ComponentDescriptor, ComponentSet, DecodedComponent};

pub const PROJECT_SHADER_ID: &str = "zeph/project-shader";

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: PROJECT_SHADER_ID,
    version: 1,
    label: "Surface Shader",
    fields: &[],
    decode,
    migrate_from: None,
};

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let binding: Binding = serde_json::from_value(Value::Object(fields.clone()))?;
    binding.validate()?;
    Ok(DecodedComponent::ProjectShader(Arc::new(binding)))
}

impl ComponentSet {
    pub fn project_shader(&self) -> Option<&Binding> {
        match &self.get(PROJECT_SHADER_ID)?.decoded {
            DecodedComponent::ProjectShader(binding) => Some(binding),
            _ => None,
        }
    }

    pub(crate) fn set_project_shader(&mut self, binding: Option<&Binding>) -> Result<()> {
        self.set_typed_component(PROJECT_SHADER_ID, binding)
    }
}
