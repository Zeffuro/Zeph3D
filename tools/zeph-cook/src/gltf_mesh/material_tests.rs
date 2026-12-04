use std::{fs, path::Path};

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
};
use serde_json::{Value, json};
use zeph_asset::{
    Asset, DependencyKind, ImportedAlphaMode, ImportedMagFilter, ImportedMinFilter,
    ImportedSampler, ImportedWrap, content_hash, embedded_texture_id,
};

use super::*;

mod emissive;
mod texture_cache;

fn triangle() -> (Value, Vec<u8>) {
    let positions = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let uvs = [0.0_f32, 0.0, 1.0, 0.0, 0.0, 1.0];
    let colors = [0.25_f32, 0.5, 0.75, 0.5].repeat(3);
    let buffer: Vec<_> = positions
        .into_iter()
        .chain(uvs)
        .chain(colors)
        .flat_map(f32::to_le_bytes)
        .collect();
    let document = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "TEXCOORD_1": 1, "COLOR_0": 2 },
            "material": 0
        }]}],
        "materials": [{
            "pbrMetallicRoughness": { "baseColorTexture": { "index": 0, "texCoord": 1 } }
        }],
        "textures": [{ "source": 0 }],
        "images": [{ "uri": "image.png" }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0] },
            { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2" },
            { "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC4" }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 24 },
            { "buffer": 0, "byteOffset": 60, "byteLength": 48 }
        ],
        "buffers": [{ "byteLength": buffer.len(), "uri": "mesh.bin" }]
    });
    (document, buffer)
}

fn png() -> Result<(Vec<u8>, Vec<u8>)> {
    let rgba = [0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 30].repeat(2);
    let mut image = Vec::new();
    PngEncoder::new(&mut image).write_image(&rgba, 3, 2, ExtendedColorType::Rgba8)?;
    Ok((rgba, image))
}

fn append_primitive(document: &mut Value, material: u32) {
    let primitives = document["meshes"][0]["primitives"].as_array_mut().unwrap();
    let mut primitive = primitives[0].clone();
    primitive["material"] = material.into();
    primitives.push(primitive);
}

#[test]
fn authored_tangents_follow_reflected_nodes_and_vertex_fetch_order() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mesh.gltf");
    let binary = directory.path().join("mesh.bin");
    let id = AssetId::parse("mesh/authored-tangent")?;
    let (mut document, mut buffer) = triangle();
    document["materials"][0] = json!({});
    document["nodes"][0]["scale"] = json!([-2, 3, 4]);
    let normal = [[0.0_f32, 0.0, 1.0]; 3];
    let tangents = [
        [1.0_f32, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.6, 0.8, 0.0, 1.0],
    ];
    let normals_offset = buffer.len();
    buffer.extend(normal.into_iter().flatten().flat_map(f32::to_le_bytes));
    let tangents_offset = buffer.len();
    buffer.extend(tangents.into_iter().flatten().flat_map(f32::to_le_bytes));
    for (attribute, shape, offset, length) in [
        ("NORMAL", "VEC3", normals_offset, 36),
        ("TANGENT", "VEC4", tangents_offset, 48),
    ] {
        let views = document["bufferViews"].as_array_mut().unwrap();
        let view = views.len();
        views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": length}));
        let accessors = document["accessors"].as_array_mut().unwrap();
        let accessor = accessors.len();
        accessors.push(json!({
            "bufferView": view, "componentType": 5126, "count": 3, "type": shape
        }));
        document["meshes"][0]["primitives"][0]["attributes"][attribute] = json!(accessor);
    }
    document["buffers"][0]["byteLength"] = json!(buffer.len());
    fs::write(&input, serde_json::to_vec(&document)?)?;
    fs::write(&binary, &buffer)?;
    let cooked = cook(&input, &id)?;
    let asset = Asset::decode(&cooked)?;
    let mesh = Mesh::decode(&asset)?;
    let tangents = mesh.authored_tangents(0).context("cooked tangent stream")?;
    for (vertex, tangent) in mesh.primitives()[0].vertices.iter().zip(tangents) {
        let expected = match vertex.position {
            [0., 0., 0.] => Vec3::NEG_X,
            [-2., 0., 0.] => Vec3::Y,
            [0., 3., 0.] => Vec3::new(-1., 2., 0.).normalize(),
            position => panic!("unexpected reflected vertex {position:?}"),
        };
        assert!((Vec3::from_slice(tangent) - expected).length() < 1e-6);
        assert_eq!(tangent[3], -1.0);
    }

    let bad_sign = tangents_offset + 3 * size_of::<f32>();
    buffer[bad_sign..bad_sign + size_of::<f32>()].copy_from_slice(&0.0_f32.to_le_bytes());
    fs::write(&binary, &buffer)?;
    let error = cook(&input, &id).unwrap_err();
    assert!(format!("{error:#}").contains("invalid glTF tangent handedness"));

    let parallel = [0.57735026_f32; 3]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    buffer[normals_offset..normals_offset + 12].copy_from_slice(&parallel);
    buffer[tangents_offset..tangents_offset + 12].copy_from_slice(&parallel);
    buffer[bad_sign..bad_sign + size_of::<f32>()].copy_from_slice(&1.0_f32.to_le_bytes());
    document["nodes"][0]["scale"] = json!([1, 1, 1]);
    fs::write(&input, serde_json::to_vec(&document)?)?;
    fs::write(&binary, &buffer)?;
    let error = cook(&input, &id).unwrap_err();
    assert!(format!("{error:#}").contains("degenerate glTF tangent basis"));

    document["meshes"][0]["primitives"][0]["attributes"]
        .as_object_mut()
        .unwrap()
        .remove("NORMAL");
    fs::write(&input, serde_json::to_vec(&document)?)?;
    let cooked = cook(&input, &id)?;
    let mesh = Mesh::decode(&Asset::decode(&cooked)?)?;
    assert!(mesh.authored_tangents(0).is_none());
    Ok(())
}

#[test]
fn vertex_color_clamps_exporter_rounding_before_static_material_multiply() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mesh.gltf");
    let binary = directory.path().join("mesh.bin");
    let id = AssetId::parse("mesh/vertex-color-rounding")?;
    let (mut document, mut buffer) = triangle();
    document["materials"][0] = json!({
        "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.75, 1.0, 0.25] }
    });
    let color_start = document["bufferViews"][2]["byteOffset"].as_u64().unwrap() as usize;
    let color = [1.000_167_8_f32, -0.000125, 0.75, 1.000_167_8];
    let colors: Vec<_> = color
        .repeat(3)
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    buffer[color_start..].copy_from_slice(&colors);
    fs::write(&input, serde_json::to_vec(&document)?)?;
    fs::write(&binary, &buffer)?;

    let cooked = cook(&input, &id)?;
    let asset = Asset::decode(&cooked)?;
    let mesh = Mesh::decode(&asset)?;
    for vertex in &mesh.primitives()[0].vertices {
        assert_eq!(vertex.color, [0.5, 0.0, 0.75, 0.25]);
    }

    for invalid in [1.001_f32, -0.001, f32::NAN, f32::INFINITY] {
        buffer[color_start..][..4].copy_from_slice(&invalid.to_le_bytes());
        fs::write(&binary, &buffer)?;
        let error = cook(&input, &id).unwrap_err();
        assert!(format!("{error:#}").contains("glTF vertex color outside 0..=1"));
    }
    Ok(())
}

#[test]
fn embeds_all_five_maps_with_matching_transfers_and_tracks_each_external_image() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mesh.gltf");
    let (mut document, buffer) = triangle();
    let (rgba, png) = png()?;
    fs::write(directory.path().join("mesh.bin"), buffer)?;
    let shared = directory.path().join("shared map.png");
    fs::write(&shared, &png)?;
    fs::write(directory.path().join("same-pixels.png"), &png)?;
    document["images"] = json!([
        { "uri": "./shared%20map.png", "mimeType": "image/png" },
        { "uri": "same-pixels.png" },
        { "uri": format!("data:image/png;base64,{}", STANDARD.encode(&png).replacen('i', "%69", 1)) },
        { "uri": "unused.png" }
    ]);
    document["samplers"] = json!([
        { "wrapS": 33648, "wrapT": 33071, "magFilter": 9728, "minFilter": 9986 }
    ]);
    document["textures"] = json!([
        { "source": 0 }, { "source": 1 }, { "source": 2 }, { "source": 2, "sampler": 0 }
    ]);
    document["materials"] = json!([
        {
            "name": "Panel",
            "doubleSided": true,
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.5, 0.75, 1.0, 0.25],
                "baseColorTexture": { "index": 0, "texCoord": 1 },
                "metallicFactor": 0.75, "roughnessFactor": 0.25,
                "metallicRoughnessTexture": { "index": 0, "texCoord": 1 }
            },
            "normalTexture": { "index": 1, "texCoord": 1, "scale": 0.75 },
            "occlusionTexture": { "index": 2, "texCoord": 1, "strength": 0.5 },
            "emissiveFactor": [0.25, 0.5, 0.75],
            "emissiveTexture": { "index": 3, "texCoord": 1 },
            "alphaMode": "MASK", "alphaCutoff": 0.25
        },
        { "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.75, 1.0, 0.25] } }
    ]);
    append_primitive(&mut document, 0);
    append_primitive(&mut document, 1);
    fs::write(&input, serde_json::to_vec(&document)?)?;
    let id = AssetId::parse("mesh/material-import-test")?;
    let cooked = cook(&input, &id)?;
    assert_eq!(cooked, cook(&input, &id)?);
    let asset = Asset::decode(&cooked)?;
    let document_id = asset
        .dependencies
        .iter()
        .find(|dep| dep.id.as_str().ends_with("/document"))
        .unwrap()
        .id
        .as_str();
    let source_prefix = document_id.strip_suffix("/document").unwrap();
    assert_eq!(asset.dependencies.len(), 4);
    for index in 0..2 {
        let image_id = format!("{source_prefix}/image-{index}");
        let dependency = asset
            .dependencies
            .iter()
            .find(|dep| dep.id.as_str() == image_id)
            .unwrap();
        assert_eq!(dependency.kind, DependencyKind::Source);
        assert_eq!(dependency.hash, content_hash(&png));
    }

    let mesh = Mesh::decode(&asset)?;
    assert_eq!(asset.schema_version, Mesh::SIDEDNESS_SCHEMA_VERSION);
    assert_eq!(
        [0, 1, 2].map(|index| mesh.primitives()[index].sidedness),
        [
            MeshSidedness::Double,
            MeshSidedness::Double,
            MeshSidedness::Front
        ]
    );
    let data = mesh.imported_materials().unwrap();
    assert_eq!(data.primitive_materials, [Some(0), Some(0), None]);
    let material = &data.materials[0];
    assert_eq!(material.name.as_deref(), Some("Panel"));
    assert_eq!(material.base_color, [0.5, 0.75, 1.0, 0.25]);
    assert_eq!((material.metallic, material.roughness), (0.75, 0.25));
    assert_eq!(material.emissive, [0.25, 0.5, 0.75]);
    assert_eq!(
        (material.normal_scale, material.occlusion_strength),
        (0.75, 0.5)
    );
    assert_eq!(
        (material.alpha_mode, material.alpha_cutoff),
        (ImportedAlphaMode::Mask, 0.25)
    );
    assert_eq!(material.base_color_texture, material.emissive_texture);
    let standard = Some(ImportedSampler {
        wrap_u: ImportedWrap::Repeat,
        wrap_v: ImportedWrap::Repeat,
        mag_filter: ImportedMagFilter::Linear,
        min_filter: ImportedMinFilter::LinearMipmapLinear,
    });
    assert_eq!(material.samplers[..4], [standard; 4]);
    assert_eq!(
        material.samplers[4],
        Some(ImportedSampler {
            wrap_u: ImportedWrap::MirrorRepeat,
            wrap_v: ImportedWrap::ClampToEdge,
            mag_filter: ImportedMagFilter::Nearest,
            min_filter: ImportedMinFilter::NearestMipmapLinear,
        })
    );
    assert_eq!(material.metallic_roughness_texture, material.normal_texture);
    assert_eq!(
        material.metallic_roughness_texture,
        material.occlusion_texture
    );
    assert_ne!(
        material.base_color_texture,
        material.metallic_roughness_texture
    );
    assert_eq!(data.textures.len(), 2);
    for (id, texture) in &data.textures {
        let pixels = texture.transcode(false)?;
        assert_eq!(id, &embedded_texture_id(texture.ktx2()));
        assert_eq!(texture.dimensions(), [3, 2]);
        assert_eq!(pixels.mips[0], rgba);
        let rgb = if texture.srgb() { 156 } else { 85 };
        assert_eq!(pixels.mips[1], [rgb, rgb, rgb, 95]);
    }
    for vertex in &mesh.primitives()[0].vertices {
        assert_eq!(vertex.color, [0.25, 0.5, 0.75, 0.5]);
        assert_eq!(vertex.uv, [vertex.position[0], vertex.position[1]]);
    }
    for vertex in &mesh.primitives()[2].vertices {
        assert_eq!(vertex.color, [0.125, 0.375, 0.75, 0.125]);
        assert_eq!(vertex.uv, [0.0; 2]);
    }

    let new_pixels = [32, 64, 128, 255].repeat(6);
    let mut replacement = Vec::new();
    PngEncoder::new(&mut replacement).write_image(&new_pixels, 3, 2, ExtendedColorType::Rgba8)?;
    fs::write(shared, &replacement)?;
    let recooked = cook(&input, &id)?;
    let after = Asset::decode(&recooked)?;
    assert_ne!(after.hash, asset.hash);
    assert_eq!(
        after
            .dependencies
            .iter()
            .filter(|dep| !asset.dependencies.contains(dep))
            .map(|dep| (dep.id.as_str(), dep.hash))
            .collect::<Vec<_>>(),
        [(
            format!("{source_prefix}/image-0").as_str(),
            content_hash(&replacement)
        )]
    );
    assert_eq!(
        Mesh::decode(&after)?
            .imported_materials()
            .unwrap()
            .textures
            .len(),
        4
    );
    Ok(())
}

#[test]
fn glb_decodes_a_jpeg_view_and_preserves_untextured_alpha_and_emission() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mesh.glb");
    let (mut document, mut buffer) = triangle();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 100).encode(
        &[112, 124, 145].repeat(4),
        2,
        2,
        ExtendedColorType::Rgb8,
    )?;
    document["images"][0] = json!({ "bufferView": 3, "mimeType": "image/jpeg" });
    document["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer": 0, "byteOffset": buffer.len(), "byteLength": jpeg.len()
    }));
    buffer.extend(jpeg);
    document["buffers"][0] = json!({ "byteLength": buffer.len() });
    document["materials"].as_array_mut().unwrap().extend([
        json!({
            "alphaMode": "BLEND",
            "doubleSided": true,
            "pbrMetallicRoughness": { "baseColorFactor": [1.0, 1.0, 1.0, 0.4] }
        }),
        json!({ "emissiveFactor": [0.25, 0.5, 1.0], "doubleSided": false }),
    ]);
    append_primitive(&mut document, 1);
    append_primitive(&mut document, 2);
    write_glb(&input, &document, buffer)?;
    let cooked = cook(&input, &AssetId::parse("mesh/jpeg")?)?;
    let asset = Asset::decode(&cooked)?;
    assert_eq!(asset.schema_version, Mesh::SIDEDNESS_SCHEMA_VERSION);
    assert_eq!(asset.dependencies.len(), 1);
    let mesh = Mesh::decode(&asset)?;
    assert_eq!(
        [0, 1, 2].map(|index| mesh.primitives()[index].sidedness),
        [
            MeshSidedness::Front,
            MeshSidedness::Double,
            MeshSidedness::Front
        ]
    );
    let data = mesh.imported_materials().unwrap();
    assert_eq!(data.primitive_materials, [Some(0), Some(1), Some(2)]);
    let color = data.materials[0].base_color_texture.as_ref().unwrap();
    let texture = data.textures[color].transcode(false)?;
    assert!(texture.srgb);
    assert_eq!(data.textures[color].dimensions(), [2, 2]);
    assert_eq!(texture.mips[1][3], 255);
    for (&actual, expected) in texture.mips[1].iter().zip([112u8, 124, 145]) {
        assert!(actual.abs_diff(expected) <= 2);
    }
    assert_eq!(data.materials[1].alpha_mode, ImportedAlphaMode::Blend);
    assert_eq!(data.materials[1].base_color[3], 0.4);
    assert_eq!(data.materials[2].emissive, [0.25, 0.5, 1.0]);
    assert_eq!(data.materials[2].alpha_mode, ImportedAlphaMode::Opaque);
    assert_eq!(
        mesh.primitives()[1].vertices[0].color,
        [0.25, 0.5, 0.75, 0.5]
    );
    Ok(())
}

#[test]
fn mirrored_node_keeps_front_winding_and_generated_normals() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mesh.gltf");
    let (mut document, buffer) = triangle();
    document["materials"][0] = json!({ "doubleSided": false });
    document["nodes"] = json!([
        { "mesh": 0 },
        { "scale": [-1, 1, 1], "children": [2] },
        { "mesh": 0 }
    ]);
    document["scenes"][0]["nodes"] = json!([0, 1]);
    fs::write(&input, serde_json::to_vec(&document)?)?;
    fs::write(directory.path().join("mesh.bin"), buffer)?;

    let cooked = cook(&input, &AssetId::parse("mesh/mirror")?)?;
    let mesh = Mesh::decode(&Asset::decode(&cooked)?)?;
    assert_eq!(mesh.primitives().len(), 2);
    for (primitive, expected_x) in mesh.primitives().iter().zip([1.0, -1.0]) {
        assert_eq!(primitive.sidedness, MeshSidedness::Front);
        let [triangle] = primitive.indices.as_chunks::<3>().0 else {
            panic!("expected one cooked triangle");
        };
        let [a, b, c] = triangle.map(|index| {
            let vertex = &primitive.vertices[index as usize];
            assert_eq!(vertex.normal, Vec3::Z.to_array());
            Vec3::from_array(vertex.position)
        });
        assert!([a, b, c].contains(&Vec3::new(expected_x, 0.0, 0.0)));
        assert_eq!((b - a).cross(c - a), Vec3::Z);
    }
    Ok(())
}

#[test]
fn rejects_malformed_image_sources_and_invalid_uvs() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mesh.gltf");
    let (document, buffer) = triangle();
    fs::write(directory.path().join("mesh.bin"), &buffer)?;
    let (_, png) = png()?;
    fs::write(directory.path().join("image.png"), &png)?;
    fs::write(directory.path().join("broken.png"), &png[..15])?;
    let mut oversized = Vec::new();
    PngEncoder::new(&mut oversized).write_image(
        &vec![0; 4097 * 4],
        4097,
        1,
        ExtendedColorType::Rgba8,
    )?;
    fs::write(directory.path().join("oversized.png"), oversized)?;
    for (image, message) in [
        (
            json!({ "uri": "image.png", "mimeType": "image/jpeg" }),
            "do not match its MIME type",
        ),
        (
            json!({ "uri": "broken.png" }),
            "read glTF PNG header or dimensions",
        ),
        (
            json!({ "uri": "oversized.png" }),
            "read glTF PNG header or dimensions",
        ),
        (
            json!({ "uri": "%2e%2e/image.png" }),
            "inside the source directory",
        ),
        (
            json!({ "uri": "folder%5cimage.png" }),
            "inside the source directory",
        ),
        (
            json!({ "uri": "foo%xx.png" }),
            "inside the source directory",
        ),
        (json!({ "uri": "missing.png" }), "locate glTF image 0"),
        (
            json!({ "uri": "data:image/png;base64,AAAA!" }),
            "decode embedded glTF image",
        ),
        (
            json!({ "uri": "data:image/webp;base64,AAAA" }),
            "unsupported glTF image MIME type",
        ),
        (json!({ "bufferView": 0 }), "image requires a MIME type"),
        (
            json!({ "uri": "image.png", "bufferView": 0, "mimeType": "image/png" }),
            "exactly one URI or buffer view",
        ),
    ] {
        let mut invalid = document.clone();
        invalid["images"][0] = image;
        assert_rejected(&input, &invalid, message)?;
    }
    let mut unreadable = document.clone();
    unreadable["accessors"][1]["count"] = 4.into();
    assert_rejected(&input, &unreadable, "invalid glTF TEXCOORD_1 accessor")?;
    let mut missing = document.clone();
    missing["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"] = 0.into();
    assert_rejected(&input, &missing, "requires TEXCOORD_0")?;
    let mut mixed = document;
    mixed["materials"][0]["normalTexture"] = json!({ "index": 0, "texCoord": 0 });
    assert_rejected(&input, &mixed, "requires TEXCOORD_0")?;
    Ok(())
}

#[test]
fn mixed_coordinates_follow_vertex_fetch_remap_and_ignore_unreferenced_vertices() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let input = directory.path().join("mixed.gltf");
    let (mut document, _) = triangle();
    let (_, png) = png()?;
    let positions = [
        9.0_f32, 9.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    ];
    let base_uvs = [9.0_f32, 9.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0];
    let normal_uvs = [0_u16, 0, u16::MAX, 0, 0, 0, u16::MAX, u16::MAX];
    let mut buffer: Vec<_> = positions
        .into_iter()
        .chain(base_uvs)
        .flat_map(f32::to_le_bytes)
        .collect();
    buffer.extend(
        normal_uvs
            .into_iter()
            .chain([3, 1, 2])
            .flat_map(u16::to_le_bytes),
    );
    document["accessors"] = json!([
        {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[9,9,0]},
        {"bufferView":1,"componentType":5126,"count":4,"type":"VEC2"},
        {"bufferView":2,"componentType":5123,"normalized":true,"count":4,"type":"VEC2"},
        {"bufferView":3,"componentType":5123,"count":3,"type":"SCALAR"}
    ]);
    document["bufferViews"] = json!([
        {"buffer":0,"byteOffset":0,"byteLength":48}, {"buffer":0,"byteOffset":48,"byteLength":32},
        {"buffer":0,"byteOffset":80,"byteLength":16}, {"buffer":0,"byteOffset":96,"byteLength":6}
    ]);
    document["buffers"] = json!([{"uri":"mesh.bin","byteLength":buffer.len()}]);
    document["meshes"][0]["primitives"][0] = json!({
        "attributes":{"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":2}, "indices":3, "material":0
    });
    document["materials"][0] = json!({
        "pbrMetallicRoughness":{"baseColorTexture":{"index":0,"texCoord":0}},
        "normalTexture":{"index":0,"texCoord":1}, "occlusionTexture":{"index":0,"texCoord":1}
    });
    fs::write(directory.path().join("mesh.bin"), buffer)?;
    fs::write(directory.path().join("image.png"), png)?;
    fs::write(&input, serde_json::to_vec(&document)?)?;
    let id = AssetId::parse("mesh/mixed-uv-test")?;
    let cooked = cook(&input, &id)?;
    assert_eq!(cooked, cook(&input, &id)?);
    let asset = Asset::decode(&cooked)?;
    assert_eq!(asset.schema_version, Mesh::UV_SETS_SCHEMA_VERSION);
    let mesh = Mesh::decode(&asset)?;
    let primitive = &mesh.primitives()[0];
    let sets = primitive.uv_sets.as_ref().unwrap();
    assert_eq!(sets.bindings, [0, 0, 1, 1, 0]);
    assert_eq!(sets.additional.len(), 1);
    assert_eq!(primitive.indices, [0, 1, 2]);
    assert_eq!(primitive.vertices.len(), 3);
    for (vertex, &[u, v]) in primitive.vertices.iter().zip(&sets.additional[0]) {
        assert_eq!(vertex.uv, vertex.position[..2]);
        assert_eq!([u, v], [1.0 - vertex.position[0], vertex.position[1]]);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn external_image_cannot_follow_a_symlink_outside_the_source_directory() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let inside = directory.path().join("inside");
    fs::create_dir(&inside)?;
    let (document, buffer) = triangle();
    fs::write(inside.join("mesh.bin"), buffer)?;
    let (_, png) = png()?;
    let outside = directory.path().join("outside.png");
    fs::write(&outside, png)?;
    std::os::unix::fs::symlink(outside, inside.join("image.png"))?;
    assert_rejected(
        &inside.join("mesh.gltf"),
        &document,
        "resolves outside the source directory",
    )
}

#[test]
fn rejects_image_source_and_mip_budgets_before_decoding_pixels() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("mesh.gltf");
    let (document, buffer) = triangle();
    fs::write(&path, serde_json::to_vec(&document)?)?;
    fs::write(directory.path().join("mesh.bin"), buffer)?;
    let (_, png) = png()?;
    fs::write(directory.path().join("image.png"), &png)?;
    let id = AssetId::parse("mesh/budget")?;
    let mut source = crate::gltf_source::load(&path, &id)?;
    let source_error = crate::gltf_image::read(&mut source, 0, &mut (png.len() - 1)).unwrap_err();
    assert!(
        source_error
            .to_string()
            .contains("image source bytes exceed")
    );
    let mut source = crate::gltf_source::load(&path, &id)?;
    let image = crate::gltf_image::read(&mut source, 0, &mut png.len())?;
    let mip_error = image
        .decoder(1)
        .err()
        .context("expected mip budget error")?;
    assert!(mip_error.to_string().contains("mip chain exceeds"));
    Ok(())
}

fn assert_rejected(path: &Path, document: &Value, message: &str) -> Result<()> {
    fs::write(path, serde_json::to_vec(document)?)?;
    let error = cook(path, &AssetId::parse("mesh/rejected")?).unwrap_err();
    assert!(format!("{error:#}").contains(message), "{error:#}");
    Ok(())
}

fn write_glb(path: &Path, document: &Value, mut buffer: Vec<u8>) -> Result<()> {
    let mut json = serde_json::to_vec(document)?;
    json.resize(json.len().next_multiple_of(4), b' ');
    buffer.resize(buffer.len().next_multiple_of(4), 0);
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend(((28 + json.len() + buffer.len()) as u32).to_le_bytes());
    bytes.extend((json.len() as u32).to_le_bytes());
    bytes.extend(*b"JSON");
    bytes.extend(json);
    bytes.extend((buffer.len() as u32).to_le_bytes());
    bytes.extend(*b"BIN\0");
    bytes.extend(buffer);
    fs::write(path, bytes)?;
    Ok(())
}
