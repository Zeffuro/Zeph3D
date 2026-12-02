use std::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};

use crate::{AlphaMode, Draw, DrawTexture, Frame};

const WRAPPER: &str = include_str!("../shaders/geometry/project_surface.wgsl");
const PARAMETER_LIMIT: usize = 8;
const SOURCE_LIMIT: usize = 64 * 1024;
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Float(f32),
    Bool(bool),
    Color([f32; 4]),
}

impl Value {
    fn wgsl_type(self) -> &'static str {
        match self {
            Self::Float(_) => "f32",
            Self::Bool(_) => "bool",
            Self::Color(_) => "vec4f",
        }
    }

    fn words(self) -> [u32; 4] {
        match self {
            Self::Float(value) => [value.to_bits(), 0, 0, 0],
            Self::Bool(value) => [f32::from(value).to_bits(), 0, 0, 0],
            Self::Color(color) => color.map(f32::to_bits),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Parameter {
    pub name: String,
    pub default: Value,
}

pub type Parameters = [[u32; 4]; PARAMETER_LIMIT];

#[derive(Debug)]
pub struct Program {
    revision: u64,
    parameters: Vec<Parameter>,
    wgsl: String,
    spirv: Vec<u8>,
}

#[derive(Clone, Copy)]
pub struct SurfaceDraw<'a> {
    pub first_vertex: u32,
    pub program: &'a Program,
    pub parameters: Parameters,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SurfaceKind {
    Mesh,
    TexturedMesh,
    Sprite,
}

impl SurfaceKind {
    pub fn from_draw(draw: Draw) -> Option<Self> {
        if draw.alpha != AlphaMode::Opaque {
            return None;
        }
        match draw.raster_texture() {
            None if !draw.is_screen_overlay() && !draw.is_particle() => Some(Self::Mesh),
            Some(DrawTexture::Sprite(_)) if !draw.is_screen_overlay() => Some(Self::Sprite),
            Some(DrawTexture::Material { .. } | DrawTexture::DetailedMaterial { .. }) => {
                Some(Self::TexturedMesh)
            }
            _ => None,
        }
    }

    pub fn fragment(self) -> &'static str {
        match self {
            Self::Mesh => "zeph_fs_mesh",
            Self::TexturedMesh => "zeph_fs_textured_mesh",
            Self::Sprite => "zeph_fs_sampled",
        }
    }

    pub fn samples_texture(self) -> bool {
        self != Self::Mesh
    }
}

impl<'a> Frame<'a> {
    pub fn project_surface(self, draw: Draw) -> Option<SurfaceDraw<'a>> {
        let index = self
            .project_surfaces
            .binary_search_by_key(&draw.first_vertex, |surface| surface.first_vertex)
            .ok()?;
        Some(self.project_surfaces[index])
    }

    pub fn project_surface_draws(self) -> impl Iterator<Item = (SurfaceKind, SurfaceDraw<'a>)> {
        self.stream_draws().iter().filter_map(move |draw| {
            Some((SurfaceKind::from_draw(*draw)?, self.project_surface(*draw)?))
        })
    }

    pub(crate) fn validate_project_surfaces(self) -> Result<()> {
        if self.project_surfaces.is_empty() {
            return Ok(());
        }
        ensure!(
            self.lighting.is_none() && self.visibility.is_none() && self.radiance_2d.is_none(),
            "project surfaces require the streamed Standard renderer"
        );
        ensure!(
            self.project_surfaces
                .windows(2)
                .all(|pair| pair[0].first_vertex < pair[1].first_vertex),
            "project surface draws must be sorted by unique vertex offsets"
        );
        ensure!(
            self.terrain
                .is_none_or(|terrain| terrain.vertices <= self.project_surfaces[0].first_vertex),
            "project surfaces cannot overlap terrain vertices"
        );
        ensure!(
            self.project_surface_draws().count() == self.project_surfaces.len(),
            "project surface must correspond to an opaque streamed mesh or cutout Sprite draw"
        );
        Ok(())
    }
}

impl Program {
    pub fn compile(path: &str, source: &str) -> Result<Self> {
        zeph_profile::scope!("Compile project surface WGSL and SPIR-V");
        ensure!(
            source.len() <= SOURCE_LIMIT,
            "{path}: shader source exceeds 64 KiB"
        );
        let parameters = read_parameters(path, source)?;
        let wgsl = wrapped_source(source, &parameters, false);
        let (module, _) = parse(path, &wgsl, Capabilities::empty())?;
        ensure!(
            module.entry_points.len() == 4
                && module.global_variables.len() == 3
                && module.overrides.is_empty(),
            "{path}: surface shaders may define helper functions and constants, without entry points, global variables, or overrides"
        );
        let native = wrapped_source(source, &parameters, true);
        let (module, info) = parse(path, &native, Capabilities::IMMEDIATES)?;
        let spirv = naga::back::spv::write_vec(&module, &info, &Default::default(), None)
            .with_context(|| format!("{path}: translating surface shader to SPIR-V"))?
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        Ok(Self {
            revision: NEXT_REVISION.fetch_add(1, Ordering::Relaxed),
            parameters,
            wgsl,
            spirv,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn parameters(&self) -> &[Parameter] {
        &self.parameters
    }

    pub fn wgsl(&self) -> &str {
        &self.wgsl
    }

    pub fn spirv(&self) -> &[u8] {
        &self.spirv
    }

    pub fn parameter_words(
        &self,
        override_value: impl Fn(&Parameter) -> Option<Value>,
    ) -> Parameters {
        let mut words = Parameters::default();
        for (slot, parameter) in words.iter_mut().zip(&self.parameters) {
            let value = override_value(parameter)
                .filter(|value| value.wgsl_type() == parameter.default.wgsl_type())
                .unwrap_or(parameter.default);
            *slot = value.words();
        }
        words
    }
}

fn read_parameters(path: &str, source: &str) -> Result<Vec<Parameter>> {
    let mut parameters: Vec<Parameter> = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let Some(declaration) = line.trim().strip_prefix("// @param ") else {
            continue;
        };
        let location = format!("{path}:{}:1", index + 1);
        ensure!(
            parameters.len() < PARAMETER_LIMIT,
            "{location}: at most eight parameters are supported"
        );
        let fields: Vec<_> = declaration.split_whitespace().collect();
        let [name, kind, rest @ ..] = fields.as_slice() else {
            bail!("{location}: expected // @param name float|bool|color default");
        };
        ensure!(
            name.bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                && !parameters.iter().any(|parameter| parameter.name == *name),
            "{location}: expected a unique parameter name beginning with a letter"
        );
        ensure!(
            naga::front::wgsl::parse_str(&format!("struct Params {{ {name}: f32 }}")).is_ok(),
            "{location}: {name} is reserved in WGSL"
        );
        let number = |word: &str| -> Result<f32> {
            let value: f32 = word
                .parse()
                .with_context(|| format!("{location}: invalid numeric default"))?;
            ensure!(
                value.is_finite(),
                "{location}: numeric defaults must be finite"
            );
            Ok(value)
        };
        let default = match (*kind, rest) {
            ("float", [word]) => Value::Float(number(word)?),
            ("bool", [word]) => Value::Bool(
                word.parse()
                    .with_context(|| format!("{location}: use true or false"))?,
            ),
            ("color", [r, g, b, a]) => {
                let color = [number(r)?, number(g)?, number(b)?, number(a)?];
                ensure!(
                    color.iter().all(|value| (0.0..=1.0).contains(value)),
                    "{location}: color defaults must be between 0 and 1"
                );
                Value::Color(color)
            }
            _ => bail!(
                "{location}: use float with one value, bool with true or false, or color with four RGBA values"
            ),
        };
        parameters.push(Parameter {
            name: (*name).to_owned(),
            default,
        });
    }
    Ok(parameters)
}

fn wrapped_source(source: &str, parameters: &[Parameter], native: bool) -> String {
    let mut wgsl = format!("{source}\n\n");
    wgsl.push_str("struct Params {\n");
    if parameters.is_empty() {
        wgsl.push_str("    zeph_unused: f32,\n");
    }
    for parameter in parameters {
        writeln!(
            wgsl,
            "    {}: {},",
            parameter.name,
            parameter.default.wgsl_type()
        )
        .unwrap();
    }
    wgsl.push_str("}\n");
    if native {
        wgsl.push_str("var<immediate> zeph_parameters: array<vec4f, 8>;\n");
    } else {
        wgsl.push_str("@group(1) @binding(0) var<uniform> zeph_parameters: array<vec4f, 8>;\n");
    }
    wgsl.push_str("fn zeph_params() -> Params { return Params(");
    if parameters.is_empty() {
        wgsl.push_str("0.0");
    }
    for (index, parameter) in parameters.iter().enumerate() {
        match parameter.default {
            Value::Float(_) => write!(wgsl, "zeph_parameters[{index}].x, "),
            Value::Bool(_) => write!(wgsl, "zeph_parameters[{index}].x != 0.0, "),
            Value::Color(_) => write!(wgsl, "zeph_parameters[{index}], "),
        }
        .unwrap();
    }
    wgsl.push_str("); }\n");
    wgsl.push_str(WRAPPER);
    wgsl
}

fn parse(
    path: &str,
    source: &str,
    capabilities: Capabilities,
) -> Result<(naga::Module, ModuleInfo)> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|error| anyhow::anyhow!("{}", error.emit_to_string_with_path(source, path)))?;
    let info = Validator::new(ValidationFlags::all(), capabilities)
        .validate(&module)
        .map_err(|error| anyhow::anyhow!("{}", error.emit_to_string_with_path(source, path)))?;
    Ok((module, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_surface_parameters_keep_source_locations_and_type_defaults() -> Result<()> {
        let body =
            "fn surface(input: Surface, params: Params) -> vec3f { return input.color.rgb; }";
        let source = format!(
            "// @param threshold float 0.5\n// @param hatch bool true\n// @param ink color 1 0 0 1\n{body}"
        );
        let program = Program::compile("assets/shader/test.wgsl", &source)?;
        assert_eq!(program.parameters().len(), 3);
        let words = program.parameter_words(|parameter| match parameter.name.as_str() {
            "threshold" => Some(Value::Bool(false)),
            "hatch" => Some(Value::Bool(false)),
            _ => None,
        });
        assert_eq!(words[0], [0.5_f32.to_bits(), 0, 0, 0]);
        assert_eq!(words[1], [0; 4]);
        assert_eq!(words[2], [1.0_f32.to_bits(), 0, 0, 1.0_f32.to_bits()]);

        for declaration in [
            "// @param threshold bool true",
            "// @param loop float 0.5",
            "// @param other float NaN",
        ] {
            let invalid = format!("{source}\n{declaration}");
            let error = Program::compile("assets/shader/test.wgsl", &invalid)
                .expect_err("invalid declaration");
            assert!(error.to_string().contains("assets/shader/test.wgsl:5:1"));
        }
        Ok(())
    }
}
