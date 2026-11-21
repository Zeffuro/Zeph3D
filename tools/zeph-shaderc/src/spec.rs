use std::{
    collections::HashSet,
    path::{Component, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shader {
    version: u32,
    pub source: PathBuf,
    pub entry_points: Vec<EntryPoint>,
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryPoint {
    pub name: String,
    pub stage: Stage,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Vertex,
    Fragment,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vertex => "vertex",
            Self::Fragment => "fragment",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub name: String,
    pub set: u32,
    pub binding: u32,
    pub kind: BindingKind,
    pub uniform: Option<Uniform>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    #[serde(rename = "sampled_texture_2d_float4")]
    SampledTexture2dFloat4,
    Sampler,
    UniformBuffer,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Uniform {
    pub size: u32,
    pub alignment: u32,
    pub fields: Vec<Field>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: FieldType,
    pub offset: u32,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Float,
    Float2,
    Float3,
    Float4,
    Int,
    Uint,
}

impl FieldType {
    pub fn components(self) -> (&'static str, u32) {
        match self {
            Self::Float => ("float32", 1),
            Self::Float2 => ("float32", 2),
            Self::Float3 => ("float32", 3),
            Self::Float4 => ("float32", 4),
            Self::Int => ("int32", 1),
            Self::Uint => ("uint32", 1),
        }
    }
}

impl Shader {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let mut shader: Self = serde_json::from_slice(bytes).context("parse shader manifest")?;
        ensure!(
            shader.version == 1,
            "unsupported shader manifest version {}",
            shader.version
        );
        ensure!(
            shader.source.extension().is_some_and(|ext| ext == "slang")
                && shader
                    .source
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "shader source must be a relative .slang path"
        );
        ensure!(
            (1..=16).contains(&shader.entry_points.len()),
            "expected 1 to 16 entry points"
        );
        unique_names(
            shader.entry_points.iter().map(|entry| entry.name.as_str()),
            "entry point",
        )?;
        let mut file_stems = HashSet::new();
        for entry in &shader.entry_points {
            let stem = entry.name.to_ascii_lowercase();
            ensure!(
                !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
                    && !matches!(
                        stem.as_bytes(),
                        [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
                    ),
                "entry point {:?} is a reserved filename",
                entry.name
            );
            ensure!(
                file_stems.insert(stem),
                "entry point filenames conflict at {:?}",
                entry.name
            );
        }
        shader
            .entry_points
            .sort_unstable_by(|a, b| a.name.cmp(&b.name));

        ensure!(shader.bindings.len() <= 64, "too many descriptor bindings");
        unique_names(
            shader.bindings.iter().map(|binding| binding.name.as_str()),
            "binding",
        )?;
        shader
            .bindings
            .sort_unstable_by_key(|binding| (binding.set, binding.binding));
        ensure!(
            shader
                .bindings
                .windows(2)
                .all(|pair| (pair[0].set, pair[0].binding) != (pair[1].set, pair[1].binding)),
            "duplicate descriptor set and binding"
        );
        for binding in &mut shader.bindings {
            ensure!(
                (binding.kind == BindingKind::UniformBuffer) == binding.uniform.is_some(),
                "binding {} must declare a uniform layout exactly when it is a uniform buffer",
                binding.name
            );
            if let Some(uniform) = &mut binding.uniform {
                uniform
                    .validate()
                    .with_context(|| format!("uniform layout for {}", binding.name))?;
            }
        }
        Ok(shader)
    }
}

impl Uniform {
    fn validate(&mut self) -> Result<()> {
        ensure!(
            self.size > 0
                && self.alignment.is_power_of_two()
                && self.size.is_multiple_of(self.alignment),
            "invalid uniform size or alignment"
        );
        ensure!(
            (1..=64).contains(&self.fields.len()),
            "expected 1 to 64 uniform fields"
        );
        unique_names(
            self.fields.iter().map(|field| field.name.as_str()),
            "uniform field",
        )?;
        self.fields.sort_unstable_by_key(|field| field.offset);
        let mut end = 0;
        for field in &self.fields {
            ensure!(
                field.size == 4 * field.ty.components().1,
                "invalid size for uniform field {}",
                field.name
            );
            ensure!(
                field.offset >= end && field.offset.is_multiple_of(4),
                "overlapping or unaligned uniform field {}",
                field.name
            );
            end = field
                .offset
                .checked_add(field.size)
                .filter(|&end| end <= self.size)
                .with_context(|| format!("uniform field {} exceeds buffer size", field.name))?;
        }
        Ok(())
    }
}

fn unique_names<'a>(names: impl Iterator<Item = &'a str>, description: &str) -> Result<()> {
    let mut seen = HashSet::new();
    for name in names {
        let mut bytes = name.bytes();
        ensure!(
            name.len() <= 128
                && bytes
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "invalid {description} name {name:?}"
        );
        ensure!(seen.insert(name), "duplicate {description} name {name:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = include_str!("../tests/fixtures/textured.json");

    #[test]
    fn invalid_contracts_fail_before_compilation() {
        for (invalid, diagnostic) in [
            (
                MANIFEST.replace("textured.slang", "../textured.slang"),
                "relative .slang path",
            ),
            (
                MANIFEST.replace("vertex_main", "Fragment_main"),
                "filenames conflict",
            ),
            (
                MANIFEST.replace("\"binding\": 1", "\"binding\": 0"),
                "duplicate descriptor set and binding",
            ),
            (
                MANIFEST.replace("\"offset\": 24", "\"offset\": 20"),
                "overlapping or unaligned uniform field",
            ),
        ] {
            let error = Shader::read(invalid.as_bytes()).unwrap_err();
            assert!(format!("{error:#}").contains(diagnostic), "{error:#}");
        }
    }
}
