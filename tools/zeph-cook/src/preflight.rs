use anyhow::{Context, Result, bail, ensure};
use gltf::json::{
    Root,
    accessor::{Accessor, ComponentType, Type},
    mesh::Semantic,
    validation::{Checked, Validate},
};

pub fn validate(root: &Root) -> Result<()> {
    // Validate ranges before glTF's POSITION hook and reader index into them.
    for (index, view) in root.buffer_views.iter().enumerate() {
        let buffer = root
            .buffers
            .get(view.buffer.value())
            .context("unknown glTF buffer")?;
        let start = view.byte_offset.map_or(0, |offset| offset.0);
        ensure!(
            buffer.byte_length.0 <= zeph_asset::MAX_FILE_BYTES as u64,
            "glTF buffer exceeds the size limit"
        );
        ensure!(
            start
                .checked_add(view.byte_length.0)
                .is_some_and(|end| end <= buffer.byte_length.0),
            "glTF view {index} exceeds its buffer"
        );
    }
    for mesh in &root.meshes {
        for primitive in &mesh.primitives {
            if let Some(material) = primitive.material {
                root.materials
                    .get(material.value())
                    .context("unknown glTF primitive material")?;
            }
            for (semantic, index) in &primitive.attributes {
                let accessor = root
                    .accessors
                    .get(index.value())
                    .context("unknown glTF attribute accessor")?;
                match semantic {
                    Checked::Valid(Semantic::Positions | Semantic::Normals) => {
                        bounds(root, accessor, AccessorKind::Float(Type::Vec3))?
                    }
                    Checked::Valid(Semantic::TexCoords(0)) => {
                        bounds(root, accessor, AccessorKind::TexCoord)?
                    }
                    Checked::Valid(Semantic::Colors(0)) => {
                        bounds(root, accessor, AccessorKind::Color)?
                    }
                    _ => {}
                }
            }
            if let Some(index) = primitive.indices {
                let accessor = root
                    .accessors
                    .get(index.value())
                    .context("unknown glTF index accessor")?;
                bounds(root, accessor, AccessorKind::Index)?;
            }
        }
    }
    let mut first = None;
    root.validate(root, gltf::json::Path::new, &mut |path, error| {
        if first.is_none() {
            first = Some((path(), error));
        }
    });
    if let Some((path, error)) = first {
        bail!("invalid glTF at {path}: {error:?}");
    }
    Ok(())
}

pub enum AccessorKind {
    Float(Type),
    TexCoord,
    Color,
    Index,
    Joints,
    Weights,
    Rotation,
}

pub fn bounds(root: &Root, accessor: &Accessor, kind: AccessorKind) -> Result<()> {
    use ComponentType::{F32, I8, I16, U8, U16, U32};
    use Type::{Scalar, Vec2, Vec3, Vec4};
    let (Checked::Valid(component), Checked::Valid(shape)) =
        (accessor.component_type, accessor.type_)
    else {
        bail!("invalid glTF accessor encoding");
    };
    let component = component.0;
    let encoding_ok = match kind {
        AccessorKind::Float(expected) => {
            shape == expected && component == F32 && !accessor.normalized
        }
        AccessorKind::Index => {
            shape == Scalar && matches!(component, U8 | U16 | U32) && !accessor.normalized
        }
        AccessorKind::Color => {
            matches!(shape, Vec3 | Vec4) && normalized_or_float(component, accessor.normalized)
        }
        AccessorKind::TexCoord => {
            shape == Vec2 && normalized_or_float(component, accessor.normalized)
        }
        AccessorKind::Joints => {
            shape == Vec4 && matches!(component, U8 | U16) && !accessor.normalized
        }
        AccessorKind::Weights => {
            shape == Vec4 && normalized_or_float(component, accessor.normalized)
        }
        AccessorKind::Rotation => {
            shape == Vec4
                && (normalized_or_float(component, accessor.normalized)
                    || matches!(component, I8 | I16) && accessor.normalized)
        }
    };
    ensure!(encoding_ok, "unexpected encoding for a glTF accessor");
    ensure!(
        accessor.sparse.is_none(),
        "sparse glTF accessors are not supported"
    );
    let view = accessor
        .buffer_view
        .and_then(|view| root.buffer_views.get(view.value()))
        .context("missing glTF accessor view")?;
    let element = (component.size() * shape.multiplicity()) as u64;
    let stride = view.byte_stride.map_or(element, |stride| stride.0 as u64);
    ensure!(
        stride >= element,
        "glTF accessor stride is shorter than an element"
    );
    let offset = accessor.byte_offset.map_or(0, |offset| offset.0);
    let size = accessor
        .count
        .0
        .checked_sub(1)
        .and_then(|count| count.checked_mul(stride))
        .and_then(|size| size.checked_add(element))
        .and_then(|size| size.checked_add(offset));
    ensure!(
        size.is_some_and(|size| size <= view.byte_length.0),
        "glTF accessor exceeds its buffer view"
    );
    Ok(())
}

fn normalized_or_float(component: ComponentType, normalized: bool) -> bool {
    matches!(
        (component, normalized),
        (ComponentType::F32, false) | (ComponentType::U8 | ComponentType::U16, true)
    )
}
