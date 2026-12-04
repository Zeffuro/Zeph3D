use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use zeph_asset::{
    ImportedAlphaMode, ImportedMagFilter, ImportedMinFilter, ImportedWrap, MeshSidedness,
    content_hash,
};

use super::*;

fn textured_fixture() -> Fixture {
    let mut fixture = Fixture::new();
    fixture.document["materials"] = json!([{
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.5, 0.75, 1, 0.25],
            "baseColorTexture": { "index": 0, "texCoord": 1 },
            "metallicRoughnessTexture": { "index": 0, "texCoord": 2 }
        },
        "normalTexture": { "index": 0, "texCoord": 3, "scale": 0.75 },
        "occlusionTexture": { "index": 0, "texCoord": 4, "strength": 0.5 },
        "emissiveTexture": { "index": 0, "texCoord": 5 },
        "emissiveFactor": [0.2, 0.3, 0.4],
        "alphaMode": "MASK",
        "alphaCutoff": 0.25,
        "doubleSided": true
    }, { "pbrMetallicRoughness": { "roughnessFactor": 0.25 } }]);
    fixture.document["textures"] = json!([{ "source": 0, "sampler": 0 }]);
    fixture.document["samplers"] = json!([
        { "wrapS": 33648, "wrapT": 33071, "magFilter": 9728, "minFilter": 9986 }
    ]);
    fixture.document["images"] = json!([{ "uri": "material.png" }]);
    let mut second = fixture.document["meshes"][0]["primitives"][0].clone();
    second["material"] = 1.into();
    for set in 1..=5 {
        let accessor = fixture.document["accessors"].as_array().unwrap().len();
        fixture.floats(
            3,
            "VEC2",
            [0.0, 0.25, 0.5, 0.75, 1.0, 1.25].map(|uv| uv + set as f32),
        );
        fixture.document["meshes"][0]["primitives"][0]["attributes"][format!("TEXCOORD_{set}")] =
            accessor.into();
    }
    let accessor = fixture.document["accessors"].as_array().unwrap().len();
    fixture.floats(3, "VEC4", [0.25, 0.5, 0.75, 0.5].repeat(3));
    fixture.document["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = accessor.into();
    let accessor = fixture.document["accessors"].as_array().unwrap().len();
    fixture.floats(3, "VEC3", [0.0, 0.0, 1.0].repeat(3));
    second["attributes"]["NORMAL"] = accessor.into();
    fixture.accessor(
        5123,
        6,
        "SCALAR",
        [2_u16, 0, 1, 1, 2, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect(),
    );
    fixture.document["meshes"][0]["primitives"][0]["indices"] = (accessor + 1).into();
    fixture.document["meshes"][0]["primitives"]
        .as_array_mut()
        .unwrap()
        .push(second);
    fixture.document["buffers"][0]["byteLength"] = fixture.buffer.len().into();
    fixture
}

fn png(pixel: [u8; 4]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes).write_image(&pixel, 1, 1, ExtendedColorType::Rgba8)?;
    Ok(bytes)
}

#[test]
fn gltf_emissive_strength_persists_untextured_skin_emission_in_gltf_and_glb() -> Result<()> {
    const EXTENSION: &str = "KHR_materials_emissive_strength";

    let directory = tempfile::tempdir()?;
    let id = AssetId::parse("animation/emissive-strength")?;
    let mut fixture = Fixture::new();
    fixture.document["extensionsUsed"] = json!([EXTENSION]);
    let material = &mut fixture.document["materials"][0];
    material["emissiveFactor"] = json!([0.25, 0.5, 1.0]);
    material["extensions"][EXTENSION] = json!({ "emissiveStrength": 4 });

    let gltf = fixture.write_gltf(directory.path())?;
    let glb = fixture.write_glb(directory.path())?;
    let external = animation::cook(&gltf, &id)?;
    let external = Asset::decode(&external)?;
    let bundled = animation::cook(&glb, &id)?;
    let bundled = Asset::decode(&bundled)?;
    assert_eq!(external.payload, bundled.payload);
    let skin = SkinAsset::decode(&bundled)?;
    let materials = skin
        .surfaces()
        .and_then(|surfaces| surfaces.materials.as_ref())
        .context("emissive skin material")?;
    assert_eq!(materials.primitive_materials, [Some(0)]);
    assert_eq!(materials.materials[0].emissive, [1.0, 2.0, 4.0]);
    assert!(materials.textures.is_empty());

    fixture.document["materials"][0]["extensions"][EXTENSION]["emissiveStrength"] = json!(-1);
    let invalid = fixture.write_glb(directory.path())?;
    let error = format!("{:#}", animation::cook(&invalid, &id).unwrap_err());
    assert!(error.contains("glTF skinned mesh 0 primitive 0"), "{error}");
    assert!(
        error.contains("emissiveStrength must be finite and nonnegative"),
        "{error}"
    );
    Ok(())
}

#[test]
fn vertex_color_clamps_exporter_rounding_before_skinned_material_multiply() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let id = AssetId::parse("animation/vertex-color-rounding")?;
    let mut fixture = Fixture::new();
    fixture.document["materials"][0]["doubleSided"] = true.into();
    let color_start = fixture.buffer.len();
    let accessor = fixture.document["accessors"].as_array().unwrap().len();
    fixture.floats(
        3,
        "VEC4",
        [1.000_167_8, -0.000125, 0.75, 1.000_167_8].repeat(3),
    );
    fixture.document["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = accessor.into();
    fixture.document["buffers"][0]["byteLength"] = fixture.buffer.len().into();
    let source = fixture.write_gltf(directory.path())?;

    let cooked = animation::cook(&source, &id)?;
    let asset = Asset::decode(&cooked)?;
    let skin = SkinAsset::decode(&asset)?;
    for vertex in skin.vertices() {
        assert_eq!(vertex.vertex.color, [0.5, 0.0, 0.5625, 0.2]);
    }

    for invalid in [1.001_f32, -0.001, f32::NAN, f32::INFINITY] {
        fixture.buffer[color_start..][..4].copy_from_slice(&invalid.to_le_bytes());
        let source = fixture.write_gltf(directory.path())?;
        let error = animation::cook(&source, &id).unwrap_err();
        assert!(format!("{error:#}").contains("glTF vertex color outside 0..=1"));
    }
    Ok(())
}

#[test]
fn textured_skin_keeps_primitive_ranges_and_every_uv_after_flat_expansion() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let image = png([64, 128, 192, 32])?;
    let image_path = directory.path().join("material.png");
    fs::write(&image_path, &image)?;
    let mut fixture = textured_fixture();
    fixture.document["nodes"][3]["name"] = "Signal Arm".into();
    let gltf = fixture.write_gltf(directory.path())?;
    let id = AssetId::parse("animation/textured-skin")?;
    let bytes = animation::cook(&gltf, &id)?;
    assert_eq!(bytes, animation::cook(&gltf, &id)?);
    let external = Asset::decode(&bytes)?;
    assert_eq!(
        external.schema_version,
        SkinAsset::JOINT_NAMES_SCHEMA_VERSION
    );
    assert_eq!(external.dependencies.len(), 3);
    let dependency = external
        .dependencies
        .iter()
        .find(|entry| entry.id.as_str().ends_with("/image-0"))
        .unwrap();
    assert_eq!(dependency.hash, content_hash(&image));

    let image_view = fixture.document["bufferViews"].as_array().unwrap().len();
    fixture.document["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "buffer": 0, "byteOffset": fixture.buffer.len(), "byteLength": image.len()
        }));
    fixture.buffer.extend(image);
    fixture
        .buffer
        .resize(fixture.buffer.len().next_multiple_of(4), 0);
    fixture.document["buffers"][0]["byteLength"] = fixture.buffer.len().into();
    fixture.document["images"] = json!([{ "bufferView": image_view, "mimeType": "image/png" }]);
    let glb = fixture.write_glb(directory.path())?;
    let bundled = animation::cook(&glb, &id)?;
    let bundled = Asset::decode(&bundled)?;
    assert_eq!(bundled.dependencies.len(), 1);
    assert_eq!(external.payload, bundled.payload);

    let skin = SkinAsset::decode(&external)?;
    assert_eq!(skin.joint_name(2), Some("Signal Arm"));
    let surfaces = skin.surfaces().unwrap();
    let [panel, solid] = surfaces.primitives.as_slice() else {
        panic!("expected two skin primitives");
    };
    assert_eq!(
        (panel.vertex_count, panel.index_count, panel.sidedness),
        (6, 6, MeshSidedness::Double)
    );
    assert_eq!(
        (solid.vertex_count, solid.index_count, solid.sidedness),
        (3, 3, MeshSidedness::Front)
    );
    assert_eq!(solid.material.roughness, 0.25);
    assert_eq!(skin.indices(), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
    let coordinates = panel.uv_sets.as_ref().unwrap();
    assert_eq!(coordinates.bindings, [0, 1, 2, 3, 4]);
    for (corner, original) in [2, 0, 1, 1, 2, 0].into_iter().enumerate() {
        let vertex = &skin.vertices()[corner].vertex;
        assert_eq!(vertex.color, [0.25, 0.5, 0.75, 0.5]);
        assert_eq!(vertex.normal, [0.0, 0.0, 1.0]);
        for role in 0..5 {
            let u = (role + 1) as f32 + 0.5 * original as f32;
            assert_eq!(
                coordinates.coordinate(vertex.uv, corner, role),
                [u, u + 0.25]
            );
        }
    }
    let materials = surfaces.materials.as_ref().unwrap();
    assert_eq!(materials.primitive_materials, [Some(0), None]);
    let material = &materials.materials[0];
    assert_eq!(
        (material.alpha_mode, material.alpha_cutoff),
        (ImportedAlphaMode::Mask, 0.25)
    );
    assert_eq!(material.base_color, [0.5, 0.75, 1.0, 0.25]);
    assert_eq!(material.emissive, [0.2, 0.3, 0.4]);
    assert_eq!(
        (material.normal_scale, material.occlusion_strength),
        (0.75, 0.5)
    );
    assert_eq!(materials.textures.len(), 2);
    for (map, srgb) in [
        (&material.base_color_texture, true),
        (&material.metallic_roughness_texture, false),
        (&material.normal_texture, false),
        (&material.occlusion_texture, false),
        (&material.emissive_texture, true),
    ] {
        assert_eq!(materials.textures[map.as_ref().unwrap()].srgb(), srgb);
    }
    for sampler in material.samplers {
        let sampler = sampler.context("expected imported sampler for each texture")?;
        assert_eq!(sampler.wrap_u, ImportedWrap::MirrorRepeat);
        assert_eq!(sampler.wrap_v, ImportedWrap::ClampToEdge);
        assert_eq!(sampler.mag_filter, ImportedMagFilter::Nearest);
        assert_eq!(sampler.min_filter, ImportedMinFilter::NearestMipmapLinear);
    }
    let replacement = png([255, 0, 0, 127])?;
    fs::write(&image_path, &replacement)?;
    let recooked = animation::cook(&gltf, &id)?;
    let after = Asset::decode(&recooked)?;
    assert_ne!(after.payload, external.payload);
    let changed: Vec<_> = after
        .dependencies
        .iter()
        .filter(|entry| !external.dependencies.contains(entry))
        .collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].id, dependency.id);
    assert_eq!(changed[0].hash, content_hash(&replacement));
    Ok(())
}

#[test]
fn textured_skin_rejects_missing_invalid_and_nonfinite_auxiliary_uvs() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let fixture = textured_fixture();
    let id = AssetId::parse("animation/textured-skin")?;
    let rejects = |fixture: &Fixture, message: &str| -> Result<()> {
        let source = fixture.write_gltf(directory.path())?;
        let error = format!("{:#}", animation::cook(&source, &id).unwrap_err());
        assert!(error.contains(message), "expected {message:?} in {error:?}");
        Ok(())
    };
    let mut missing = fixture.clone();
    missing.document["meshes"][0]["primitives"][0]["attributes"]
        .as_object_mut()
        .unwrap()
        .remove("TEXCOORD_3");
    rejects(&missing, "requires TEXCOORD_3")?;
    let mut invalid = fixture.clone();
    let accessor = fixture.document["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_3"]
        .as_u64()
        .unwrap() as usize;
    invalid.document["accessors"][accessor]["normalized"] = true.into();
    rejects(&invalid, "invalid glTF TEXCOORD_3 accessor")?;
    let mut nonfinite = fixture;
    let view_index = nonfinite.document["accessors"][accessor]["bufferView"]
        .as_u64()
        .unwrap() as usize;
    let view = &nonfinite.document["bufferViews"][view_index];
    let offset = view["byteOffset"].as_u64().unwrap() as usize;
    nonfinite.buffer[offset..offset + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    rejects(&nonfinite, "non-finite mesh UV coordinate")?;
    Ok(())
}

#[test]
fn different_opaque_factors_preserve_surfaces_without_an_imported_material_table() -> Result<()> {
    let mut fixture = Fixture::new();
    fixture.document["materials"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "pbrMetallicRoughness": { "roughnessFactor": 0.125 }
        }));
    let primitives = fixture.document["meshes"][0]["primitives"]
        .as_array_mut()
        .unwrap();
    let mut second = primitives[0].clone();
    second["material"] = 1.into();
    primitives.push(second);
    let directory = tempfile::tempdir()?;
    let path = fixture.write_gltf(directory.path())?;
    let bytes = animation::cook(&path, &AssetId::parse("animation/material-factors")?)?;
    let skin = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    let surfaces = skin.surfaces().unwrap();
    assert!(surfaces.materials.is_none());
    assert_eq!(surfaces.primitives.len(), 2);
    assert_eq!(surfaces.primitives[0].material.roughness, 0.5);
    assert_eq!(surfaces.primitives[1].material.roughness, 0.125);
    assert_eq!(skin.vertices()[0].vertex.color, [0.5, 0.25, 0.75, 0.2]);
    assert_eq!(skin.indices(), [0, 1, 2, 3, 4, 5]);
    Ok(())
}
