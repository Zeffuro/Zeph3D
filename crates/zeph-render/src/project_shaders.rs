use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_rhi::project_surface::{Parameters, Program, Value};

use crate::{EntityVisual, Project, Scene, ViewStyle};

pub use zeph_rhi::project_surface::{Parameter, Value as ParameterValue};

pub const STARTER: &str = include_str!("../../../projects/showcase/assets/shader/harbor-ink.wgsl");

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub shader: AssetId,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::recipe::deserialize_unique_map"
    )]
    pub parameters: BTreeMap<String, Override>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Override {
    Float(f32),
    Bool(bool),
    Color([f32; 4]),
}

impl From<Override> for Value {
    fn from(value: Override) -> Self {
        match value {
            Override::Float(value) => Self::Float(value),
            Override::Bool(value) => Self::Bool(value),
            Override::Color(value) => Self::Color(value),
        }
    }
}

impl From<Value> for Override {
    fn from(value: Value) -> Self {
        match value {
            Value::Float(value) => Self::Float(value),
            Value::Bool(value) => Self::Bool(value),
            Value::Color(value) => Self::Color(value),
        }
    }
}

impl Binding {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.shader.as_str().starts_with("shader/"),
            "expected a shader/ asset ID"
        );
        ensure!(
            self.parameters.len() <= 8,
            "at most eight shader parameter overrides are supported"
        );
        for value in self.parameters.values() {
            ensure!(
                match value {
                    Override::Float(value) => value.is_finite(),
                    Override::Bool(_) => true,
                    Override::Color(value) => value.iter().all(|value| (0.0..=1.0).contains(value)),
                },
                "shader parameter values must be finite and colors must stay between 0 and 1"
            );
        }
        Ok(())
    }

    pub(crate) fn words(&self, program: &Program) -> Parameters {
        program.parameter_words(|parameter| {
            self.parameters
                .get(&parameter.name)
                .copied()
                .map(Value::from)
        })
    }
}

#[derive(Debug)]
pub(crate) struct LoadedShader {
    source: String,
    pub(crate) program: Arc<Program>,
}

impl LoadedShader {
    fn new(path: &str, source: String) -> Result<Self> {
        let program = Arc::new(Program::compile(path, &source)?);
        Ok(Self { source, program })
    }
}

pub fn read_source(assets: &RuntimeAssetDir, id: &AssetId) -> Result<String> {
    assets.load_project_shader(id)
}

pub fn validate_source(path: &Path, source: &str) -> Result<()> {
    Program::compile(&path.display().to_string(), source)?;
    Ok(())
}

pub fn supports_visual(visual: &EntityVisual) -> bool {
    matches!(
        visual,
        EntityVisual::Cube | EntityVisual::Sprite { .. } | EntityVisual::Mesh { .. }
    )
}

pub fn supports_scene(scene: &Scene) -> bool {
    scene.style == ViewStyle::Standard && scene.hdr().is_none() && scene.entities().is_some()
}

impl Project {
    pub fn project_shader_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.scenes
            .iter()
            .filter_map(Scene::entities)
            .flat_map(|scene| &scene.entities)
            .chain(self.prefabs.values().flat_map(|prefab| &prefab.entities))
            .filter_map(|entity| Some(&entity.components.project_shader()?.shader))
    }

    pub fn project_shader_parameters(&self, id: &AssetId) -> Option<&[Parameter]> {
        Some(self.project_shaders.get(id)?.program.parameters())
    }

    pub(crate) fn load_project_shaders(&mut self, assets: &RuntimeAssetDir) -> Result<()> {
        let ids = self.project_shader_ids().cloned().collect::<BTreeSet<_>>();
        for id in ids {
            let source = read_source(assets, &id)?;
            let path = assets.relative_path(&id)?;
            let shader = LoadedShader::new(&format!("assets/{path}"), source)?;
            self.project_shaders.insert(id, shader);
        }
        Ok(())
    }

    pub(crate) fn prepare_project_shader(
        &self,
        id: &AssetId,
        path: &Path,
        source: &str,
    ) -> Result<Option<LoadedShader>> {
        if self
            .project_shaders
            .get(id)
            .is_some_and(|shader| shader.source == source)
        {
            return Ok(None);
        }
        LoadedShader::new(&path.display().to_string(), source.to_owned()).map(Some)
    }

    pub(crate) fn install_project_shader(&mut self, id: AssetId, shader: Option<LoadedShader>) {
        if let Some(shader) = shader {
            self.project_shaders.insert(id, shader);
        }
    }
}
