use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

use crate::spec::{Binding, BindingKind, EntryPoint, FieldType, Uniform};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Program {
    version: String,
    global_scope: Scope,
    entry_points: Vec<ReflectedEntry>,
}

#[derive(Deserialize)]
struct ReflectedEntry {
    name: String,
    stage: String,
    scope: Scope,
}

#[derive(Deserialize)]
struct Scope {
    kind: String,
    #[serde(default)]
    parameters: Vec<Variable>,
}

#[derive(Deserialize)]
struct Variable {
    name: String,
    binding: Option<Slot>,
    #[serde(default)]
    bindings: Vec<Slot>,
    #[serde(rename = "type")]
    ty: Value,
}

#[derive(Deserialize)]
struct Slot {
    kind: String,
    index: Option<u32>,
    #[serde(default)]
    space: u32,
    count: Option<u32>,
    offset: Option<u32>,
    size: Option<u32>,
}

pub fn validate(raw: &[u8], entry: &EntryPoint, bindings: &[Binding]) -> Result<Value> {
    let document: Value = serde_json::from_slice(raw).context("parse Slang reflection JSON")?;
    let reflected: Program =
        serde_json::from_value(document.clone()).context("read Slang reflection layout")?;
    ensure!(
        reflected.version == "1.1",
        "unsupported Slang reflection schema {}",
        reflected.version
    );
    let [actual] = reflected.entry_points.as_slice() else {
        anyhow::bail!("expected one reflected entry point");
    };
    ensure!(
        actual.name == entry.name && actual.stage == entry.stage.as_str(),
        "expected {} {}, reflected {} {}",
        entry.stage.as_str(),
        entry.name,
        actual.stage,
        actual.name
    );
    ensure!(
        actual.scope.kind == "none" && actual.scope.parameters.iter().all(is_varying),
        "entry-point scope contains unsupported non-varying parameters"
    );
    ensure!(
        reflected.global_scope.kind == "none",
        "global scope contains an implicit resource block"
    );

    let mut actual_bindings = BTreeMap::new();
    for parameter in reflected.global_scope.parameters {
        let name = parameter.name.clone();
        ensure!(
            actual_bindings.insert(name.clone(), parameter).is_none(),
            "duplicate reflected binding {name:?}"
        );
    }
    for binding in bindings {
        let actual = actual_bindings
            .remove(&binding.name)
            .with_context(|| format!("missing reflected binding {:?}", binding.name))?;
        validate_binding(&actual, binding)
            .with_context(|| format!("binding {:?}", binding.name))?;
    }
    ensure!(
        actual_bindings.is_empty(),
        "unexpected reflected bindings {:?}",
        actual_bindings.keys().collect::<Vec<_>>()
    );
    Ok(document)
}

fn is_varying(variable: &Variable) -> bool {
    variable
        .binding
        .iter()
        .chain(&variable.bindings)
        .all(|slot| matches!(slot.kind.as_str(), "varyingInput" | "varyingOutput"))
        && is_varying_type(&variable.ty)
}

fn is_varying_type(ty: &Value) -> bool {
    let kind = ty["kind"].as_str();
    if !ty["sizes"].as_array().into_iter().flatten().all(|size| {
        matches!(
            size["kind"].as_str(),
            Some("varyingInput" | "varyingOutput")
        )
    }) {
        return false;
    }
    match kind {
        Some("scalar" | "vector" | "matrix") => true,
        Some("array") => is_varying_type(&ty["elementType"]),
        Some("struct") => ty["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().all(|field| is_varying_type(&field["type"]))),
        _ => false,
    }
}

fn validate_binding(actual: &Variable, expected: &Binding) -> Result<()> {
    let slot = single_slot(actual, "descriptorTableSlot")?;
    ensure!(
        slot.count.unwrap_or(1) == 1,
        "descriptor arrays are unsupported"
    );
    let index = slot.index.context("missing descriptor binding index")?;
    ensure!(
        slot.space == expected.set && index == expected.binding,
        "expected set {} binding {}, reflected set {} binding {index}",
        expected.set,
        expected.binding,
        slot.space
    );
    let ty = &actual.ty;
    let kind_matches = match expected.kind {
        BindingKind::SampledTexture2dFloat4 => {
            ty["kind"] == "resource"
                && ty["baseShape"] == "texture2D"
                && ty.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        matches!(key.as_str(), "kind" | "baseShape" | "resultType" | "sizes")
                    })
                })
                && matches_type(&ty["resultType"], FieldType::Float4)
        }
        BindingKind::Sampler => ty["kind"] == "samplerState",
        BindingKind::UniformBuffer => ty["kind"] == "constantBuffer",
    };
    ensure!(
        kind_matches,
        "expected {:?}, reflected type {ty}",
        expected.kind
    );
    if let Some(uniform) = &expected.uniform {
        validate_uniform(&ty["elementVarLayout"], uniform)?;
    }
    Ok(())
}

fn validate_uniform(layout: &Value, expected: &Uniform) -> Result<()> {
    let ty = &layout["type"];
    ensure!(
        ty["kind"] == "struct",
        "uniform buffer requires a flat struct"
    );
    let binding = &layout["binding"];
    ensure!(
        binding["kind"] == "uniform" && binding["offset"] == 0 && binding["size"] == expected.size,
        "expected uniform size {}, reflected layout {binding}",
        expected.size
    );
    let sizes = ty["sizes"]
        .as_array()
        .context("missing uniform struct size")?;
    ensure!(
        sizes.len() == 1
            && sizes[0]["kind"] == "uniform"
            && sizes[0]["value"] == expected.size
            && sizes[0]["alignment"] == expected.alignment,
        "expected uniform size {} and alignment {}, reflected sizes {sizes:?}",
        expected.size,
        expected.alignment
    );

    let fields: Vec<Variable> =
        serde_json::from_value(ty["fields"].clone()).context("read uniform fields")?;
    let mut actual = BTreeMap::new();
    for field in &fields {
        ensure!(
            actual.insert(field.name.as_str(), field).is_none(),
            "duplicate reflected uniform field {:?}",
            field.name
        );
    }
    for field in &expected.fields {
        let reflected = actual
            .remove(field.name.as_str())
            .with_context(|| format!("missing uniform field {:?}", field.name))?;
        let slot = single_slot(reflected, "uniform")?;
        ensure!(
            slot.offset == Some(field.offset)
                && slot.size == Some(field.size)
                && matches_type(&reflected.ty, field.ty),
            "uniform field {:?} expected {:?} at {} ({} bytes), reflected type {} at {:?} ({:?} bytes)",
            field.name,
            field.ty,
            field.offset,
            field.size,
            reflected.ty,
            slot.offset,
            slot.size
        );
    }
    ensure!(
        actual.is_empty(),
        "unexpected uniform fields {:?}",
        actual.keys().collect::<Vec<_>>()
    );
    Ok(())
}

fn single_slot<'a>(variable: &'a Variable, kind: &str) -> Result<&'a Slot> {
    variable
        .binding
        .as_ref()
        .filter(|slot| variable.bindings.is_empty() && slot.kind == kind)
        .with_context(|| {
            format!(
                "parameter {:?} requires a single {kind} binding",
                variable.name
            )
        })
}

fn matches_type(ty: &Value, expected: FieldType) -> bool {
    let (scalar, count) = expected.components();
    let scalar_type = if count == 1 {
        ty
    } else {
        if ty["kind"] != "vector" || ty["elementCount"] != count {
            return false;
        }
        &ty["elementType"]
    };
    scalar_type["kind"] == "scalar" && scalar_type["scalarType"] == scalar
}
