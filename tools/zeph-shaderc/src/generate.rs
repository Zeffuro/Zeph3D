use std::fmt::{self, Write};

use crate::spec::Shader;

const TYPES: &str = "\
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage { Vertex, Fragment }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryPoint {
    pub name: &'static str,
    pub stage: Stage,
    pub spirv: &'static [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindingKind { SampledTexture2dFloat4, Sampler, UniformBuffer }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldType { Float, Float2, Float3, Float4, Int, Uint }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UniformField {
    pub name: &'static str,
    pub ty: FieldType,
    pub offset: u32,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UniformLayout {
    pub size: u32,
    pub alignment: u32,
    pub fields: &'static [UniformField],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Binding {
    pub name: &'static str,
    pub set: u32,
    pub binding: u32,
    pub kind: BindingKind,
    pub uniform: Option<UniformLayout>,
}
";

pub fn rust(shader: &Shader) -> Result<String, fmt::Error> {
    let mut code = TYPES.to_owned();
    writeln!(code, "\npub const ENTRY_POINTS: &[EntryPoint] = &[")?;
    for entry in &shader.entry_points {
        let name = &entry.name;
        let filename = format!("{name}.spv");
        writeln!(
            code,
            "    EntryPoint {{ name: {name:?}, stage: Stage::{:?}, spirv: include_bytes!({filename:?}) }},",
            entry.stage,
        )?;
    }
    writeln!(code, "];\n\npub const BINDINGS: &[Binding] = &[")?;
    for entry in &shader.bindings {
        writeln!(
            code,
            "    Binding {{ name: {:?}, set: {}, binding: {}, kind: BindingKind::{:?},",
            entry.name, entry.set, entry.binding, entry.kind,
        )?;
        if let Some(uniform) = &entry.uniform {
            writeln!(
                code,
                "        uniform: Some(UniformLayout {{ size: {}, alignment: {}, fields: &[",
                uniform.size, uniform.alignment
            )?;
            for field in &uniform.fields {
                writeln!(
                    code,
                    "            UniformField {{ name: {:?}, ty: FieldType::{:?}, offset: {}, size: {} }},",
                    field.name, field.ty, field.offset, field.size
                )?;
            }
            writeln!(code, "        ] }}),")?;
        } else {
            writeln!(code, "        uniform: None,")?;
        }
        writeln!(code, "    }},")?;
    }
    writeln!(code, "];")?;
    Ok(code)
}

pub fn slots(shader: &Shader) -> Result<String, fmt::Error> {
    let mut code = String::from("#[rustfmt::skip]\npub const SLOTS: &[(&str, u32, u32)] = &[\n");
    for entry in &shader.bindings {
        writeln!(
            code,
            "    ({:?}, {}, {}),",
            entry.name, entry.set, entry.binding
        )?;
    }
    writeln!(code, "];")?;
    Ok(code)
}
