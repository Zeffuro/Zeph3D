use std::{
    collections::HashSet,
    fmt::Write,
    path::{Component, Path},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use glam::{Mat3, Mat4, Vec3, Vec4};
use gltf::{buffer::Source, mesh::Mode};
use zeph_asset::{
    AssetId, AssetKind, Dependency, DependencyKind, MAX_FILE_BYTES, Mesh, MeshMaterial,
    MeshPrimitive, MeshVertex, content_hash, encode, read_file,
};

pub fn cook(path: &Path, id: &AssetId) -> Result<Vec<u8>> {
    let path = path
        .canonicalize()
        .with_context(|| format!("find {}", path.display()))?;
    let root = path.parent().context("glTF source directory is missing")?;
    let source = read_file(&path)?;
    let model = gltf::Gltf::from_slice_without_validation(&source).context("parse glTF")?;
    crate::preflight::validate(model.as_json())?;
    let mut source_name = String::from("source/");
    for byte in content_hash(id.as_str().as_bytes()) {
        write!(&mut source_name, "{byte:02x}")?;
    }
    let mut dependencies = vec![Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse(format!("{source_name}/document"))?,
        hash: content_hash(&source),
    }];
    let buffers = load_buffers(&model, root, &source_name, &mut dependencies)?;
    let mesh = import_scene(&model, &buffers)?;
    encode(
        id,
        AssetKind::Mesh,
        Mesh::SCHEMA_VERSION,
        &dependencies,
        &mesh.encode_payload(),
    )
}

fn load_buffers(
    model: &gltf::Gltf,
    root: &Path,
    source_name: &str,
    dependencies: &mut Vec<Dependency>,
) -> Result<Vec<Vec<u8>>> {
    let mut all_bytes = 0;
    let mut buffers = Vec::new();
    for buffer in model.buffers() {
        ensure!(buffer.index() < 1023, "too many glTF buffers");
        let mut data = match buffer.source() {
            Source::Bin => model
                .blob
                .as_ref()
                .context("glTF declares a missing GLB buffer")?
                .clone(),
            Source::Uri(uri) if uri.starts_with("data:") => {
                let (header, bytes) = uri
                    .split_once(',')
                    .context("invalid glTF buffer data URI")?;
                ensure!(
                    header.ends_with(";base64"),
                    "glTF data buffers must be base64-encoded"
                );
                STANDARD
                    .decode(bytes)
                    .context("decode embedded glTF buffer")?
            }
            Source::Uri(uri) => {
                let name = percent_encoding::percent_decode_str(uri)
                    .decode_utf8()
                    .context("non-UTF-8 glTF buffer URI")?;
                let relative = Path::new(name.as_ref());
                ensure!(
                    !name.contains(['\\', ':', '#', '?', '\0'])
                        && relative
                            .components()
                            .all(|part| matches!(part, Component::Normal(_))),
                    "glTF buffer URI must be a relative file inside the source directory"
                );
                let path = root
                    .join(relative)
                    .canonicalize()
                    .context("locate glTF buffer")?;
                ensure!(
                    path.starts_with(root),
                    "glTF buffer resolves outside the source directory"
                );
                let data = read_file(&path)?;
                dependencies.push(Dependency {
                    kind: DependencyKind::Source,
                    id: AssetId::parse(format!("{source_name}/buffer-{}", buffer.index()))?,
                    hash: content_hash(&data),
                });
                data
            }
        };
        ensure!(
            data.len() >= buffer.length(),
            "glTF buffer {} is shorter than declared",
            buffer.index()
        );
        all_bytes += data.len();
        ensure!(
            all_bytes <= MAX_FILE_BYTES,
            "total glTF buffer size exceeds the limit"
        );
        data.truncate(buffer.length());
        buffers.push(data);
    }
    Ok(buffers)
}

fn import_scene(model: &gltf::Gltf, buffers: &[Vec<u8>]) -> Result<Mesh> {
    let scene = model
        .default_scene()
        .or_else(|| model.scenes().next())
        .context("glTF contains no scene")?;
    let mut stack: Vec<_> = scene.nodes().map(|node| (node, Mat4::IDENTITY)).collect();
    stack.reverse();
    let mut visited = HashSet::new();
    let mut primitives = Vec::new();
    let mut total_bytes = 0;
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
                let primitive =
                    import_primitive(primitive, transform, buffers).with_context(|| {
                        format!("import glTF mesh {} at node {}", mesh.index(), node.index())
                    })?;
                total_bytes += primitive.vertices.len() * size_of::<MeshVertex>()
                    + primitive.indices.len() * size_of::<u32>();
                ensure!(
                    total_bytes <= MAX_FILE_BYTES,
                    "imported glTF mesh exceeds the size limit"
                );
                primitives.push(primitive);
            }
        }
    }
    Mesh::new(primitives)
}

fn import_primitive(
    primitive: gltf::Primitive<'_>,
    transform: Mat4,
    buffers: &[Vec<u8>],
) -> Result<MeshPrimitive> {
    ensure!(
        primitive.mode() == Mode::Triangles,
        "only triangle-list glTF primitives are supported"
    );
    ensure!(
        primitive.morph_targets().len() == 0,
        "morph targets require the animated mesh pipeline"
    );
    let material = primitive.material();
    let pbr = material.pbr_metallic_roughness();
    ensure!(
        material.alpha_mode() == gltf::material::AlphaMode::Opaque,
        "this mesh schema requires opaque materials"
    );
    ensure!(
        pbr.base_color_texture().is_none()
            && pbr.metallic_roughness_texture().is_none()
            && material.normal_texture().is_none()
            && material.emissive_texture().is_none()
            && material.occlusion_texture().is_none(),
        "textured glTF materials require the texture cooker"
    );
    let mesh_material = MeshMaterial {
        metallic: pbr.metallic_factor(),
        roughness: pbr.roughness_factor(),
    };
    mesh_material.validate()?;
    let base_color = pbr.base_color_factor();
    ensure!(
        base_color.iter().all(|value| (0.0..=1.0).contains(value)),
        "glTF base color factor outside 0..=1"
    );
    let base_color = Vec4::from_array(base_color);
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
    ensure!(
        vertex_count > 0 && vertex_count <= MAX_FILE_BYTES / size_of::<MeshVertex>(),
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
            color: base_color.to_array(),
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
    if let Some(uvs) = reader.read_tex_coords(0) {
        let uvs = uvs.into_f32();
        ensure!(
            uvs.len() == vertex_count,
            "glTF UVs must match vertex count"
        );
        for (vertex, uv) in vertices.iter_mut().zip(uvs) {
            vertex.uv = uv;
        }
    } else {
        ensure!(
            primitive.get(&gltf::Semantic::TexCoords(0)).is_none(),
            "glTF UV buffer is unreadable"
        );
    }
    if let Some(colors) = reader.read_colors(0) {
        let colors = colors.into_rgba_f32();
        ensure!(
            colors.len() == vertex_count,
            "glTF colors must match vertex count"
        );
        for (vertex, color) in vertices.iter_mut().zip(colors) {
            vertex.color = (Vec4::from_array(color) * base_color).to_array();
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
        material: mesh_material,
    };
    optimized.validate()?;
    meshopt::optimize_vertex_cache_in_place(&mut optimized.indices, optimized.vertices.len());
    let vertex_count =
        meshopt::optimize_vertex_fetch_in_place(&mut optimized.indices, &mut optimized.vertices);
    optimized.vertices.truncate(vertex_count);
    Ok(optimized)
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
    use zeph_asset::Asset;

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
        assert_eq!(mesh.primitives().len(), 2);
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
        assert_eq!(cooked.schema_version, Mesh::SCHEMA_VERSION);
        assert_eq!(cooked.dependencies.len(), original.dependencies.len());
        assert_ne!(cooked.hash, original.hash);
        let mesh = Mesh::decode(&cooked)?;
        assert_eq!(mesh.primitives()[1], original_mesh.primitives()[1]);
        assert_eq!(
            mesh.primitives()[1].material,
            MeshMaterial {
                metallic: 1.0,
                roughness: 1.0
            }
        );
        let primitive = &mesh.primitives()[0];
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
