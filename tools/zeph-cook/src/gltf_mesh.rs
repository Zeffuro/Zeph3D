use std::{collections::HashSet, path::Path};

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Vec3, Vec4};
use gltf::{Semantic, json::accessor::Type, mesh::Mode};
use zeph_asset::{
    AssetId, AssetKind, MAX_FILE_BYTES, Mesh, MeshPrimitive, MeshSidedness, MeshVertex, encode,
};

use crate::{
    gltf_material::{MaterialCooker, PrimitiveMaterial},
    gltf_shared_texture::SharedTextures,
    gltf_source::SourceDocument,
    gltf_uv::UvSelection,
    mesh_import::MeshTextures,
    preflight::{self, AccessorKind},
};

mod lod;
#[cfg(test)]
mod material_tests;

#[cfg(test)]
pub fn cook(path: &Path, id: &AssetId) -> Result<Vec<u8>> {
    cook_internal(path, id, false, None, &MeshTextures::default())
}

#[cfg(test)]
pub fn cook_shared(
    path: &Path,
    id: &AssetId,
    generate_lods: bool,
    root: &Path,
    cache: Option<&Path>,
) -> Result<Vec<u8>> {
    let shared = SharedTextures::open(root, cache)?;
    cook_internal(
        path,
        id,
        generate_lods,
        Some(&shared),
        &MeshTextures::default(),
    )
}

pub(crate) fn cook_internal(
    path: &Path,
    id: &AssetId,
    generate_lods: bool,
    shared: Option<&SharedTextures>,
    textures: &MeshTextures,
) -> Result<Vec<u8>> {
    let mut source = crate::gltf_source::load(path, id)?;
    let mesh = import_scene(&mut source, shared, textures)?;
    let mesh = if generate_lods {
        lod::generate(mesh)?
    } else {
        mesh
    };
    encode(
        id,
        AssetKind::Mesh,
        mesh.schema_version(),
        &source.dependencies,
        &mesh.encode_payload(),
    )
}

fn import_scene(
    source: &mut SourceDocument,
    shared: Option<&SharedTextures>,
    textures: &MeshTextures,
) -> Result<Mesh> {
    let model = &source.model;
    let scene = model
        .default_scene()
        .or_else(|| model.scenes().next())
        .context("glTF contains no scene")?;
    let mut stack: Vec<_> = scene.nodes().map(|node| (node, Mat4::IDENTITY)).collect();
    stack.reverse();
    let mut visited = HashSet::new();
    let mut primitives = Vec::new();
    let mut materials = MaterialCooker::default();
    let mut slots = Vec::new();
    let mut authored_tangents = Vec::new();
    let mut total_bytes = 29;
    while let Some((node, parent)) = stack.pop() {
        ensure!(
            visited.insert(node.index()),
            "glTF scene contains a cycle or shared node {}",
            node.index()
        );
        ensure!(
            node.skin().is_none(),
            "skin import requires the animated mesh pipeline"
        );
        let transform = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        ensure!(
            transform.is_finite(),
            "non-finite transform at glTF node {}",
            node.index()
        );
        let children: Vec<_> = node.children().collect();
        stack.extend(children.into_iter().rev().map(|child| (child, transform)));
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                ensure!(primitives.len() < 16_384, "too many mesh primitives");
                let context = || {
                    format!(
                        "import glTF mesh {} primitive {} at node {}",
                        mesh.index(),
                        primitive.index(),
                        node.index()
                    )
                };
                let material = materials
                    .select(primitive.material(), model.as_json())
                    .with_context(context)?;
                let (imported, tangents) = import_primitive(
                    &primitive,
                    transform,
                    &source.buffers,
                    material,
                    model.as_json(),
                )
                .with_context(context)?;
                total_bytes += 17
                    + imported.vertices.len() * size_of::<MeshVertex>()
                    + imported.indices.len() * size_of::<u32>();
                if let Some(sets) = &imported.uv_sets {
                    total_bytes +=
                        sets.bindings.len() + sets.additional.len() * imported.vertices.len() * 8;
                }
                if let Some(tangents) = &tangents {
                    total_bytes += tangents.len() * size_of::<[f32; 4]>();
                }
                ensure!(
                    total_bytes <= MAX_FILE_BYTES,
                    "imported glTF mesh exceeds the size limit"
                );
                primitives.push(imported);
                slots.push(material.slot);
                authored_tangents.push(tangents);
            }
        }
    }
    let mut mesh = Mesh::new(primitives)?;
    if authored_tangents.iter().any(Option::is_some) {
        total_bytes += size_of::<u16>() + authored_tangents.len();
        mesh = mesh.with_authored_tangents(authored_tangents)?;
    }
    if mesh.has_separate_uvs() {
        total_bytes += mesh.primitives().len();
    }
    if let Some(materials) = materials.finish_with_shared_textures(
        slots,
        source,
        MAX_FILE_BYTES.saturating_sub(total_bytes),
        shared,
        textures,
    )? {
        mesh.with_material_dependencies(materials, &source.dependencies)
    } else {
        Ok(mesh)
    }
}

fn import_primitive(
    primitive: &gltf::Primitive<'_>,
    transform: Mat4,
    buffers: &[Vec<u8>],
    material: PrimitiveMaterial,
    root: &gltf::json::Root,
) -> Result<(MeshPrimitive, Option<Vec<[f32; 4]>>)> {
    ensure!(
        primitive.mode() == Mode::Triangles,
        "only triangle-list glTF primitives are supported"
    );
    ensure!(
        primitive.morph_targets().len() == 0,
        "morph targets require the animated mesh pipeline"
    );
    let uv_selection = UvSelection::new(material.tex_coords);
    let linear = Mat3::from_mat4(transform);
    let determinant = linear.determinant();
    ensure!(
        determinant.is_finite() && determinant != 0.0,
        "singular glTF mesh transform"
    );
    let normal_matrix = linear.inverse().transpose();
    ensure!(
        normal_matrix.is_finite(),
        "invalid glTF mesh normal transform"
    );
    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
    let positions = reader
        .read_positions()
        .context("missing glTF position buffer")?;
    let vertex_count = positions.len();
    let tangent_accessor = primitive
        .get(&Semantic::Normals)
        .and_then(|_| primitive.get(&Semantic::Tangents));
    let tangent_bytes = tangent_accessor
        .as_ref()
        .map_or(0, |_| size_of::<[f32; 4]>());
    ensure!(
        vertex_count > 0
            && vertex_count
                <= MAX_FILE_BYTES
                    / (size_of::<MeshVertex>()
                        + 8 * uv_selection.additional_count()
                        + tangent_bytes),
        "invalid glTF vertex count"
    );
    let mut indices = match reader.read_indices() {
        Some(indices) => {
            let indices = indices.into_u32();
            ensure!(
                indices.len() <= MAX_FILE_BYTES / size_of::<u32>(),
                "too many glTF indices"
            );
            indices.collect::<Vec<_>>()
        }
        None => {
            ensure!(
                primitive.indices().is_none(),
                "glTF index buffer is unreadable"
            );
            (0..vertex_count as u32).collect()
        }
    };
    ensure!(
        !indices.is_empty() && indices.len().is_multiple_of(3),
        "glTF index count is not a triangle list"
    );
    ensure!(
        indices.iter().all(|&index| (index as usize) < vertex_count),
        "glTF index outside vertex buffer"
    );
    if determinant < 0.0 {
        for triangle in indices.as_chunks_mut::<3>().0 {
            triangle.swap(1, 2);
        }
    }
    let mut vertices: Vec<_> = positions
        .map(|position| MeshVertex {
            position: transform
                .transform_point3(Vec3::from_array(position))
                .to_array(),
            normal: [0.0; 3],
            uv: [0.0; 2],
            color: material.vertex_color.to_array(),
        })
        .collect();
    if let Some(normals) = reader.read_normals() {
        ensure!(
            normals.len() == vertex_count,
            "glTF normals must match vertex count"
        );
        for (vertex, normal) in vertices.iter_mut().zip(normals) {
            let normal = Vec3::from_array(normal);
            ensure!(normal.is_finite(), "glTF contains a non-finite normal");
            vertex.normal = (normal_matrix * normal).normalize_or_zero().to_array();
        }
    } else {
        ensure!(
            primitive.get(&gltf::Semantic::Normals).is_none(),
            "glTF normal buffer is unreadable"
        );
        generate_normals(&mut vertices, &indices);
    }
    let tangents = tangent_accessor
        .map(|accessor| {
            preflight::bounds(
                root,
                &root.accessors[accessor.index()],
                AccessorKind::Float(Type::Vec4),
            )
            .context("invalid glTF TANGENT accessor")?;
            let tangents = reader
                .read_tangents()
                .context("glTF tangent buffer is unreadable")?;
            transform_tangents(tangents, &vertices, linear, determinant.signum())
        })
        .transpose()?;
    let uv_sets = uv_selection.read(
        primitive,
        root,
        |set| reader.read_tex_coords(set),
        vertices.iter_mut().map(|vertex| &mut vertex.uv),
    )?;
    if let Some(colors) = reader.read_colors(0) {
        let colors = colors.into_rgba_f32();
        ensure!(
            colors.len() == vertex_count,
            "glTF colors must match vertex count"
        );
        for (vertex, color) in vertices.iter_mut().zip(colors) {
            let color = crate::gltf_color::clamp_vertex_color(color)?;
            vertex.color = if material.slot.is_none() {
                (Vec4::from_array(color) * material.vertex_color).to_array()
            } else {
                color
            };
        }
    } else {
        ensure!(
            primitive.get(&gltf::Semantic::Colors(0)).is_none(),
            "glTF color buffer is unreadable"
        );
    }
    let mut optimized = MeshPrimitive {
        vertices,
        indices,
        material: material.factors,
        uv_sets,
        sidedness: if primitive.material().double_sided() {
            MeshSidedness::Double
        } else {
            MeshSidedness::Front
        },
    };
    optimized.validate()?;
    let mut tangents = tangents;
    meshopt::optimize_vertex_cache_in_place(&mut optimized.indices, optimized.vertices.len());
    if optimized.uv_sets.is_some() || tangents.is_some() {
        let mut mapped = vec![u32::MAX; optimized.vertices.len()];
        let mut order = Vec::with_capacity(optimized.vertices.len());
        for index in &mut optimized.indices {
            let old = *index as usize;
            let target = &mut mapped[old];
            if *target == u32::MAX {
                *target = order.len() as u32;
                order.push(old);
            }
            *index = *target;
        }
        optimized.vertices = order
            .iter()
            .map(|&index| optimized.vertices[index])
            .collect();
        if let Some(sets) = &mut optimized.uv_sets {
            for channel in &mut sets.additional {
                *channel = order.iter().map(|&index| channel[index]).collect();
            }
        }
        if let Some(tangents) = &mut tangents {
            *tangents = order.iter().map(|&index| tangents[index]).collect();
        }
    } else {
        let vertex_count = meshopt::optimize_vertex_fetch_in_place(
            &mut optimized.indices,
            &mut optimized.vertices,
        );
        optimized.vertices.truncate(vertex_count);
    }
    Ok((optimized, tangents))
}

fn transform_tangents(
    source: impl ExactSizeIterator<Item = [f32; 4]>,
    vertices: &[MeshVertex],
    linear: Mat3,
    handedness: f32,
) -> Result<Vec<[f32; 4]>> {
    ensure!(
        source.len() == vertices.len(),
        "glTF tangents must match vertex count"
    );
    source
        .zip(vertices)
        .map(|([x, y, z, sign], vertex)| {
            ensure!(
                sign == -1.0 || sign == 1.0,
                "invalid glTF tangent handedness"
            );
            let raw = Vec3::new(x, y, z);
            ensure!(
                (raw.length_squared() - 1.0).abs() <= 1e-3,
                "glTF tangent direction must be a finite unit vector"
            );
            let tangent = (linear * raw).as_dvec3();
            let normal = Vec3::from_array(vertex.normal).as_dvec3();
            let cross = normal.cross(tangent);
            ensure!(
                cross.length_squared() > normal.length_squared() * tangent.length_squared() * 1e-12,
                "degenerate glTF tangent basis"
            );
            let tangent = cross.cross(normal).normalize().as_vec3();
            Ok(tangent.extend(sign * handedness).to_array())
        })
        .collect()
}

fn generate_normals(vertices: &mut [MeshVertex], indices: &[u32]) {
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|index| index as usize);
        let [p, q, r] = [a, b, c].map(|index| Vec3::from_array(vertices[index].position));
        let normal = (q - p).cross(r - p);
        for index in [a, b, c] {
            vertices[index].normal = (Vec3::from_array(vertices[index].normal) + normal).to_array();
        }
    }
    for vertex in vertices {
        vertex.normal = Vec3::from_array(vertex.normal)
            .normalize_or_zero()
            .to_array();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use zeph_asset::{Asset, MeshMaterial};

    const SOURCE: &str = include_str!("../../../projects/showcase/source/beacon.gltf");
    const BUFFER: &[u8] = include_bytes!("../../../projects/showcase/source/beacon.bin");

    #[test]
    fn reference_mesh_is_deterministic_and_tracks_external_sources() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let input = directory.path().join("beacon.gltf");
        let binary = directory.path().join("beacon.bin");
        fs::write(&input, SOURCE)?;
        fs::write(&binary, BUFFER)?;
        let id = AssetId::parse("mesh/beacon")?;
        let before = cook(&input, &id)?;
        assert_eq!(before, cook(&input, &id)?);
        let asset = Asset::decode(&before)?;
        let mesh = Mesh::decode(&asset)?;
        assert_eq!(asset.schema_version, Mesh::SIDEDNESS_SCHEMA_VERSION);
        assert_eq!(mesh.primitives().len(), 2);
        assert!(
            mesh.primitives()
                .iter()
                .all(|primitive| primitive.sidedness == MeshSidedness::Front)
        );
        assert_eq!(
            mesh.primitives()
                .iter()
                .map(|p| p.indices.len())
                .sum::<usize>(),
            72
        );
        assert_eq!(asset.dependencies.len(), 2);
        assert!(mesh.bounds().max[1] > 1.0);

        let mut modified = BUFFER.to_vec();
        modified[..4].copy_from_slice(&0.01_f32.to_le_bytes());
        fs::write(&binary, modified)?;
        let after = cook(&input, &id)?;
        let after = Asset::decode(&after)?;
        assert_eq!(after.id, id);
        assert_ne!(after.hash, asset.hash);
        assert!(!asset.dependencies_match(&after.dependencies));
        Ok(())
    }

    #[test]
    fn rejects_bad_accessor_references_sizes_and_index_data() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let input = directory.path().join("beacon.gltf");
        let binary = directory.path().join("beacon.bin");
        fs::write(&binary, BUFFER)?;
        let id = AssetId::parse("mesh/beacon")?;
        let mut json: serde_json::Value = serde_json::from_str(SOURCE)?;
        json["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = 9999.into();
        fs::write(&input, serde_json::to_vec(&json)?)?;
        assert!(
            cook(&input, &id)
                .unwrap_err()
                .to_string()
                .contains("unknown glTF attribute")
        );
        let mut json: serde_json::Value = serde_json::from_str(SOURCE)?;
        json["accessors"][0]["count"] = u64::MAX.into();
        fs::write(&input, serde_json::to_vec(&json)?)?;
        assert!(
            cook(&input, &id)
                .unwrap_err()
                .to_string()
                .contains("exceeds its buffer view")
        );
        fs::write(&input, SOURCE)?;
        let mut indices = BUFFER.to_vec();
        indices[BUFFER.len() - 2..].copy_from_slice(&u16::MAX.to_le_bytes());
        fs::write(&binary, indices)?;
        assert!(
            format!("{:#}", cook(&input, &id).unwrap_err()).contains("index outside vertex buffer")
        );
        Ok(())
    }

    #[test]
    fn cooks_material_factors_per_primitive_and_rejects_malformed_materials() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let input = directory.path().join("beacon.gltf");
        fs::write(&input, SOURCE)?;
        fs::write(directory.path().join("beacon.bin"), BUFFER)?;
        let id = AssetId::parse("mesh/beacon")?;
        let original = cook(&input, &id)?;
        let original = Asset::decode(&original)?;
        let original_mesh = Mesh::decode(&original)?;
        let mut document: serde_json::Value = serde_json::from_str(SOURCE)?;
        document["materials"] = serde_json::json!([{
            "doubleSided": true,
            "pbrMetallicRoughness": {
                "metallicFactor": 0.75,
                "roughnessFactor": 0.25,
                "baseColorFactor": [0.5, 0.25, 0.75, 1.0]
            }
        }]);
        document["meshes"][0]["primitives"][0]["material"] = 0.into();
        fs::write(&input, serde_json::to_vec(&document)?)?;
        let cooked = cook(&input, &id)?;
        assert_eq!(cooked, cook(&input, &id)?);
        let cooked = Asset::decode(&cooked)?;
        assert_eq!(cooked.schema_version, Mesh::SIDEDNESS_SCHEMA_VERSION);
        assert_eq!(cooked.dependencies.len(), original.dependencies.len());
        assert_ne!(cooked.hash, original.hash);
        let mesh = Mesh::decode(&cooked)?;
        assert!(mesh.imported_materials().is_none());
        assert_eq!(mesh.primitives()[1], original_mesh.primitives()[1]);
        assert_eq!(
            mesh.primitives()[1].material,
            MeshMaterial {
                metallic: 1.0,
                roughness: 1.0
            }
        );
        let primitive = &mesh.primitives()[0];
        assert_eq!(primitive.sidedness, MeshSidedness::Double);
        assert_eq!(
            primitive.material,
            MeshMaterial {
                metallic: 0.75,
                roughness: 0.25
            }
        );
        for (vertex, before) in primitive
            .vertices
            .iter()
            .zip(&original_mesh.primitives()[0].vertices)
        {
            assert_eq!(
                vertex.color,
                (Vec4::from_array(before.color) * Vec4::new(0.5, 0.25, 0.75, 1.0)).to_array()
            );
        }

        for (factor, value, message) in [
            ("metallicFactor", serde_json::json!(-0.2), "metallic factor"),
            (
                "roughnessFactor",
                serde_json::json!(1.2),
                "roughness factor",
            ),
            (
                "baseColorFactor",
                serde_json::json!([1.2, 1.0, 1.0, 1.0]),
                "base color factor",
            ),
            (
                "baseColorTexture",
                serde_json::json!({"index": 9999}),
                "invalid glTF",
            ),
        ] {
            let mut invalid = document.clone();
            invalid["materials"][0]["pbrMetallicRoughness"][factor] = value;
            fs::write(&input, serde_json::to_vec(&invalid)?)?;
            assert!(format!("{:#}", cook(&input, &id).unwrap_err()).contains(message));
        }
        document["meshes"][0]["primitives"][0]["material"] = 9999.into();
        fs::write(&input, serde_json::to_vec(&document)?)?;
        assert!(
            cook(&input, &id)
                .unwrap_err()
                .to_string()
                .contains("unknown glTF primitive material")
        );
        Ok(())
    }

    #[test]
    fn glb_binary_chunk_imports_the_same_mesh() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let gltf = directory.path().join("beacon.gltf");
        let glb = directory.path().join("beacon.glb");
        fs::write(&gltf, SOURCE)?;
        fs::write(directory.path().join("beacon.bin"), BUFFER)?;
        let mut document: serde_json::Value = serde_json::from_str(SOURCE)?;
        document["buffers"][0]
            .as_object_mut()
            .unwrap()
            .remove("uri");
        let mut json = serde_json::to_vec(&document)?;
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + json.len() + BUFFER.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(*b"JSON");
        bytes.extend(json);
        bytes.extend((BUFFER.len() as u32).to_le_bytes());
        bytes.extend(*b"BIN\0");
        bytes.extend(BUFFER);
        fs::write(&glb, bytes)?;
        let id = AssetId::parse("mesh/beacon")?;
        let external = cook(&gltf, &id)?;
        let bundled = cook(&glb, &id)?;
        let bundled = Asset::decode(&bundled)?;
        assert_eq!(bundled.dependencies.len(), 1);
        assert_eq!(
            Mesh::decode(&bundled)?,
            Mesh::decode(&Asset::decode(&external)?)?
        );
        Ok(())
    }
}
