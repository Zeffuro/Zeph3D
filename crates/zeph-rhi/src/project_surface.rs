use std::{
    error::Error,
    fmt::Write,
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};

use crate::{AlphaMode, Draw, DrawTexture, Frame};

const WRAPPER: &str = include_str!("../shaders/geometry/project_surface.wgsl");
const PARAMETER_LIMIT: usize = 8;
/// Maximum authored surface shader size in UTF-8 bytes.
pub const SOURCE_LIMIT: usize = 64 * 1024;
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceDiagnostic {
    pub message: String,
    /// UTF-8 byte range in the authored source.
    pub source_range: Option<Range<usize>>,
}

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
        let CheckedSource {
            parameters,
            wgsl,
            module,
            info,
        } = check_source(source, Some(path)).map_err(|failure| failure.error)?;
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

/// Checks the authored shader on the CPU without generating SPIR-V.
pub fn validate_source(source: &str) -> Result<(), SourceDiagnostic> {
    check_source(source, None)
        .map(|_| ())
        .map_err(|failure| SourceDiagnostic {
            message: failure.error.to_string(),
            source_range: failure.source_range,
        })
}

struct CheckedSource {
    parameters: Vec<Parameter>,
    wgsl: String,
    module: naga::Module,
    info: ModuleInfo,
}

struct ValidationFailure {
    error: anyhow::Error,
    source_range: Option<Range<usize>>,
}

fn check_source(source: &str, path: Option<&str>) -> Result<CheckedSource, ValidationFailure> {
    let diagnostic = |message: &'static str, source_range| ValidationFailure {
        error: path.map_or_else(
            || anyhow::anyhow!(message),
            |path| anyhow::anyhow!("{path}: {message}"),
        ),
        source_range,
    };
    if source.len() > SOURCE_LIMIT {
        return Err(diagnostic("shader source exceeds 64 KiB", None));
    }

    let parameters = read_parameters(source, path)?;
    let wgsl = wrapped_source(source, &parameters, false);
    let (module, _) = parse(source, &wgsl, path, Capabilities::empty())?;
    if module.entry_points.len() != 4
        || module.global_variables.len() != 3
        || !module.overrides.is_empty()
    {
        let spans = module
            .global_variables
            .iter()
            .map(|(handle, _)| module.global_variables.get_span(handle))
            .chain(
                module
                    .overrides
                    .iter()
                    .map(|(handle, _)| module.overrides.get_span(handle)),
            );
        return Err(diagnostic(
            "surface shaders may define helper functions and constants, without entry points, global variables, or overrides",
            authored_ranges(source, spans).next(),
        ));
    }

    let native = wrapped_source(source, &parameters, true);
    let (module, info) = parse(source, &native, path, Capabilities::IMMEDIATES)?;
    Ok(CheckedSource {
        parameters,
        wgsl,
        module,
        info,
    })
}

fn read_parameters(source: &str, path: Option<&str>) -> Result<Vec<Parameter>, ValidationFailure> {
    let mut parameters = Vec::new();
    let mut offset = 0;
    for (index, line) in source.split_inclusive('\n').enumerate() {
        let start = offset + line.len() - line.trim_start().len();
        offset += line.len();
        let line = line.trim();
        if let Some(declaration) = line.strip_prefix("// @param ") {
            let location =
                path.map_or_else(String::new, |path| format!("{path}:{}:1: ", index + 1));
            let parameter =
                read_parameter(declaration, &location, &parameters).map_err(|error| {
                    ValidationFailure {
                        error,
                        source_range: Some(start..start + line.len()),
                    }
                })?;
            parameters.push(parameter);
        }
    }
    Ok(parameters)
}

fn read_parameter(
    declaration: &str,
    location: &str,
    parameters: &[Parameter],
) -> Result<Parameter> {
    ensure!(
        parameters.len() < PARAMETER_LIMIT,
        "{location}at most eight parameters are supported"
    );
    let fields: Vec<_> = declaration.split_whitespace().collect();
    let [name, kind, rest @ ..] = fields.as_slice() else {
        bail!("{location}expected // @param name float|bool|color default");
    };
    ensure!(
        name.bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && !parameters.iter().any(|parameter| parameter.name == *name),
        "{location}expected a unique parameter name beginning with a letter"
    );
    ensure!(
        naga::front::wgsl::parse_str(&format!("struct Params {{ {name}: f32 }}")).is_ok(),
        "{location}{name} is reserved in WGSL"
    );
    let number = |word: &str| -> Result<f32> {
        let value: f32 = word
            .parse()
            .with_context(|| format!("{location}invalid numeric default"))?;
        ensure!(
            value.is_finite(),
            "{location}numeric defaults must be finite"
        );
        Ok(value)
    };
    let default = match (*kind, rest) {
        ("float", [word]) => Value::Float(number(word)?),
        ("bool", [word]) => Value::Bool(
            word.parse()
                .with_context(|| format!("{location}use true or false"))?,
        ),
        ("color", [r, g, b, a]) => {
            let color = [number(r)?, number(g)?, number(b)?, number(a)?];
            ensure!(
                color.iter().all(|value| (0.0..=1.0).contains(value)),
                "{location}color defaults must be between 0 and 1"
            );
            Value::Color(color)
        }
        _ => bail!(
            "{location}use float with one value, bool with true or false, or color with four RGBA values"
        ),
    };
    Ok(Parameter {
        name: (*name).to_owned(),
        default,
    })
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
    source: &str,
    wrapped: &str,
    path: Option<&str>,
    capabilities: Capabilities,
) -> Result<(naga::Module, ModuleInfo), ValidationFailure> {
    let module = naga::front::wgsl::parse_str(wrapped).map_err(|error| ValidationFailure {
        error: anyhow::anyhow!(path.map_or_else(
            || error.message().to_owned(),
            |path| error.emit_to_string_with_path(wrapped, path),
        )),
        source_range: authored_ranges(source, error.labels().map(|(span, _)| span)).next(),
    })?;
    let info = Validator::new(ValidationFlags::all(), capabilities)
        .validate(&module)
        .map_err(|error| ValidationFailure {
            error: anyhow::anyhow!(path.map_or_else(
                || {
                    let mut message = error.to_string();
                    let mut cause = error.source();
                    while let Some(error) = cause {
                        write!(message, ": {error}").unwrap();
                        cause = error.source();
                    }
                    message
                },
                |path| error.emit_to_string_with_path(wrapped, path),
            )),
            // Naga adds nested validation spans after their enclosing spans.
            source_range: authored_ranges(source, error.spans().map(|(span, _)| *span)).last(),
        })?;
    Ok((module, info))
}

fn authored_ranges(
    source: &str,
    spans: impl Iterator<Item = naga::Span>,
) -> impl Iterator<Item = Range<usize>> {
    spans
        .filter_map(naga::Span::to_range)
        .filter(move |range| source.get(range.clone()).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_SOURCE: &str =
        "fn surface(input: Surface, params: Params) -> vec3f { return input.color.rgb; }";

    #[test]
    fn project_surface_parameters_keep_source_locations_and_type_defaults() -> Result<()> {
        let source = format!(
            "// @param threshold float 0.5\n// @param hatch bool true\n// @param ink color 1 0 0 1\n{VALID_SOURCE}"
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

    #[test]
    fn project_surface_diagnostics_report_syntax_and_unicode_byte_ranges() {
        let source = "// 光\r\nfn surface(input: Surface, params: Params) -> vec3f { return input.color.rgb }";
        let diagnostic = validate_source(source).expect_err("missing semicolon");
        let end = source.len();
        assert_eq!(diagnostic.source_range, Some(end - 1..end));
        assert!(diagnostic.message.contains("expected"));
        let compile_error = Program::compile("assets/shader/test.wgsl", source)
            .expect_err("full compile reports the same syntax failure");
        assert!(
            compile_error
                .to_string()
                .contains("assets/shader/test.wgsl:2:")
        );

        let source = "// 光\nfn surface(input: Surface, params: Params) -> vec3f { return café; }";
        let diagnostic = validate_source(source).expect_err("unknown Unicode identifier");
        let start = source.find("café").unwrap();
        assert_eq!(diagnostic.source_range, Some(start..start + "café".len()));
        assert!(diagnostic.message.contains("café"));
    }

    #[test]
    fn project_surface_diagnostics_report_validation_errors() {
        let source = VALID_SOURCE.replace("input.color.rgb", "3u");
        let diagnostic = validate_source(&source).expect_err("return type mismatch");
        let range = diagnostic.source_range.expect("authored return expression");
        assert_eq!(&source[range], "3u");
        assert!(diagnostic.message.contains("return"));
    }

    #[test]
    fn project_surface_diagnostics_do_not_map_generated_spans() {
        let diagnostic = validate_source("").expect_err("missing surface entry function");
        assert_eq!(diagnostic.source_range, None);
        assert!(diagnostic.message.contains("surface"));
    }

    #[test]
    fn project_surface_diagnostics_preserve_parameters_and_source_limit() {
        let valid = format!("// @param strength float 0.5\n{VALID_SOURCE}");
        assert_eq!(validate_source(&valid), Ok(()));

        let declaration = "// @param strength float NaN";
        let source = format!("// 光\r\n  {declaration}\r\n{VALID_SOURCE}");
        let diagnostic = validate_source(&source).expect_err("nonfinite default");
        let range = diagnostic.source_range.expect("authored declaration");
        assert_eq!(&source[range], declaration);
        assert!(diagnostic.message.contains("finite"));

        let source = format!("{}//{}", VALID_SOURCE, " ".repeat(SOURCE_LIMIT));
        let diagnostic = validate_source(&source).expect_err("source maximum");
        assert_eq!(diagnostic.source_range, None);
        assert!(diagnostic.message.contains("64 KiB"));
    }

    #[test]
    fn project_surface_diagnostics_preserve_surface_restrictions() {
        let source = format!("var<private> unexpected_global: f32;\n{VALID_SOURCE}");
        let diagnostic = validate_source(&source).expect_err("global variable");
        let range = diagnostic
            .source_range
            .expect("authored global declaration");
        assert!(source[range].contains("unexpected_global"));
        assert!(
            diagnostic
                .message
                .contains("without entry points, global variables, or overrides")
        );
    }
}
