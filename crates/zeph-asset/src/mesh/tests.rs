use std::collections::BTreeMap;

use super::*;
use crate::{AssetId, Texture, encode};

#[test]
fn sidedness_payload_keeps_optional_materials_and_rejects_bad_flags() -> Result<()> {
    let legacy = Asset::decode(include_bytes!(
        "../../../../projects/showcase/assets/mesh/beacon.zasset"
    ))?;
    let mut primitives = Mesh::decode(&legacy)?.primitives;
    assert!(
        primitives
            .iter()
            .all(|primitive| primitive.sidedness == MeshSidedness::Legacy)
    );
    primitives[0].sidedness = MeshSidedness::Front;
    primitives[1].sidedness = MeshSidedness::Double;
    let mesh = Mesh::new(primitives)?;
    assert_eq!(mesh.schema_version(), Mesh::SIDEDNESS_SCHEMA_VERSION);
    let decode = |payload: &[u8]| {
        let bytes = encode(
            &legacy.id,
            AssetKind::Mesh,
            Mesh::SIDEDNESS_SCHEMA_VERSION,
            &[],
            payload,
        )?;
        Mesh::decode(&Asset::decode(&bytes)?)
    };
    let payload = mesh.encode_payload();
    assert_eq!(decode(&payload)?, mesh);
    let mut invalid_side = payload.clone();
    invalid_side[28 + 8 + MATERIAL_BYTES] = 3;
    assert!(
        decode(&invalid_side)
            .unwrap_err()
            .to_string()
            .contains("sidedness")
    );
    let mut invalid_flag = payload;
    *invalid_flag.last_mut().unwrap() = 2;
    assert!(
        decode(&invalid_flag)
            .unwrap_err()
            .to_string()
            .contains("table flag")
    );
    Ok(())
}

#[test]
fn imported_material_metadata_survives_roundtrip_and_rejects_bad_bindings() -> Result<()> {
    let decode_mesh = || {
        Mesh::decode(&Asset::decode(include_bytes!(
            "../../../../projects/showcase/assets/mesh/beacon.zasset"
        ))?)
    };
    let color = Texture::from_ktx2(include_bytes!("../../tests/fixtures/odd-uastc.ktx2").to_vec())?;
    let normal = Texture::from_ktx2(include_bytes!("../../tests/fixtures/odd-rgba.ktx2").to_vec())?;
    let color_id = embedded_texture_id(color.ktx2());
    let normal_id = embedded_texture_id(normal.ktx2());
    let material = ImportedMaterial {
        name: Some("Signal Coat".into()),
        base_color: [1.0, 0.6, 0.25, 0.8],
        metallic: 0.5,
        roughness: 0.6,
        base_color_texture: Some(color_id.clone()),
        metallic_roughness_texture: None,
        normal_texture: Some(normal_id.clone()),
        normal_scale: 0.75,
        occlusion_texture: None,
        occlusion_strength: 1.0,
        emissive: [0.0; 3],
        emissive_texture: None,
        alpha_mode: ImportedAlphaMode::Mask,
        alpha_cutoff: 0.3,
        samplers: [None; 5],
    };
    let imported = || MeshMaterials {
        primitive_materials: vec![Some(0), None],
        materials: vec![material.clone()],
        textures: BTreeMap::from([
            (color_id.clone(), color.clone()),
            (normal_id.clone(), normal.clone()),
        ]),
    };
    let mesh = decode_mesh()?.with_materials(imported())?;
    let id = AssetId::parse("mesh/textured-beacon")?;
    let bytes = encode(
        &id,
        AssetKind::Mesh,
        mesh.schema_version(),
        &[],
        &mesh.encode_payload(),
    )?;
    let asset = Asset::decode(&bytes)?;
    assert_eq!(
        asset.schema_version,
        Mesh::IMPORTED_MATERIALS_SCHEMA_VERSION
    );
    assert_eq!(Mesh::decode(&asset)?, mesh);

    let mut emitting = imported();
    emitting.materials[0].emissive = [0.0, 4.5, 16.25];
    emitting.materials[0].emissive_texture = Some(color_id.clone());
    let emitting = decode_mesh()?.with_materials(emitting)?;
    assert_eq!(emitting.schema_version(), mesh.schema_version());
    let bytes = encode(
        &id,
        AssetKind::Mesh,
        emitting.schema_version(),
        &[],
        &emitting.encode_payload(),
    )?;
    assert_eq!(Mesh::decode(&Asset::decode(&bytes)?)?, emitting);

    for invalid in [-0.125, f32::NAN, f32::INFINITY] {
        let mut malformed = imported();
        malformed.materials[0].emissive[1] = invalid;
        assert!(
            decode_mesh()?
                .with_materials(malformed)
                .unwrap_err()
                .to_string()
                .contains("emissive factor")
        );
    }
    let mut overbright_base = imported();
    overbright_base.materials[0].base_color[1] = 4.5;
    assert!(decode_mesh()?.with_materials(overbright_base).is_err());
    let mut invalid_occlusion = imported();
    invalid_occlusion.materials[0].occlusion_strength = 4.5;
    assert!(decode_mesh()?.with_materials(invalid_occlusion).is_err());

    let sampler = ImportedSampler {
        wrap_u: ImportedWrap::Repeat,
        wrap_v: ImportedWrap::MirrorRepeat,
        mag_filter: ImportedMagFilter::Linear,
        min_filter: ImportedMinFilter::NearestMipmapLinear,
    };
    let mut sampled = imported();
    sampled.materials[0].samplers[0] = Some(sampler);
    let sampled = decode_mesh()?.with_materials(sampled)?;
    assert_eq!(
        sampled.schema_version(),
        Mesh::IMPORTED_SAMPLERS_SCHEMA_VERSION
    );
    let bytes = encode(
        &id,
        AssetKind::Mesh,
        sampled.schema_version(),
        &[],
        &sampled.encode_payload(),
    )?;
    assert_eq!(Mesh::decode(&Asset::decode(&bytes)?)?, sampled);
    let mislabeled = encode(
        &id,
        AssetKind::Mesh,
        Mesh::IMPORTED_MATERIALS_SCHEMA_VERSION,
        &[],
        &sampled.encode_payload(),
    )?;
    assert!(Mesh::decode(&Asset::decode(&mislabeled)?).is_err());
    let mut sided = sampled;
    sided.primitives[0].sidedness = MeshSidedness::Double;
    let materials = Arc::try_unwrap(sided.imported_materials.unwrap()).unwrap();
    let sided = Mesh::new(sided.primitives)?.with_materials(materials)?;
    let bytes = encode(
        &id,
        AssetKind::Mesh,
        sided.schema_version(),
        &[],
        &sided.encode_payload(),
    )?;
    assert_eq!(Mesh::decode(&Asset::decode(&bytes)?)?, sided);
    let mut unused_sampler = imported();
    unused_sampler.materials[0].samplers[1] = Some(sampler);
    assert!(decode_mesh()?.with_materials(unused_sampler).is_err());

    let mut missing = imported();
    missing.textures.remove(&color_id);
    assert!(
        decode_mesh()?
            .with_materials(missing)
            .unwrap_err()
            .to_string()
            .contains("is missing")
    );
    let mut swapped = imported();
    swapped.materials[0].base_color_texture = Some(normal_id.clone());
    assert!(
        decode_mesh()?
            .with_materials(swapped)
            .unwrap_err()
            .to_string()
            .contains("transfer function")
    );
    let mut invalid_slot = imported();
    invalid_slot.primitive_materials[0] = Some(2);
    assert!(
        decode_mesh()?
            .with_materials(invalid_slot)
            .unwrap_err()
            .to_string()
            .contains("material slots")
    );
    Ok(())
}

#[test]
fn mesh_roundtrip_and_structural_corruption() -> Result<()> {
    let id = AssetId::parse("mesh/test")?;
    let vertices = [[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [0.0, 1.0, 3.0]].map(|position| MeshVertex {
        position,
        normal: [0.0, 0.0, 1.0],
        uv: [0.0, 0.0],
        color: [1.0; 4],
    });
    let mesh = Mesh::new(vec![MeshPrimitive {
        vertices: vertices.to_vec(),
        indices: vec![0, 1, 2],
        material: MeshMaterial {
            metallic: 0.8,
            roughness: 0.25,
        },
        sidedness: MeshSidedness::Legacy,
        uv_sets: None,
    }])?;
    let mut payload = mesh.encode_payload();
    let data = encode(&id, AssetKind::Mesh, Mesh::SCHEMA_VERSION, &[], &payload)?;
    assert_eq!(Mesh::decode(&Asset::decode(&data)?)?, mesh);
    *payload.last_mut().unwrap() = 1;
    let data = encode(&id, AssetKind::Mesh, Mesh::SCHEMA_VERSION, &[], &payload)?;
    assert!(Mesh::decode(&Asset::decode(&data)?).is_err());
    let data = encode(&id, AssetKind::Mesh, 7, &[], &mesh.encode_payload())?;
    assert!(Mesh::decode(&Asset::decode(&data)?).is_err());
    for (start, value, factor) in [(36, f32::NAN, "metallic"), (40, 1.1, "roughness")] {
        let mut payload = mesh.encode_payload();
        payload[start..start + size_of::<f32>()].copy_from_slice(&value.to_le_bytes());
        let data = encode(&id, AssetKind::Mesh, Mesh::SCHEMA_VERSION, &[], &payload)?;
        assert!(
            Mesh::decode(&Asset::decode(&data)?)
                .unwrap_err()
                .to_string()
                .contains(factor)
        );
    }
    Ok(())
}

#[test]
fn migrates_the_shipped_v1_beacon() -> Result<()> {
    let bytes = include_bytes!("../../../../projects/showcase/assets/mesh/beacon.zasset");
    let asset = Asset::decode(bytes)?;
    assert_eq!(asset.schema_version, 1);
    let mesh = Mesh::decode(&asset)?;
    assert_eq!(mesh.primitives().len(), 2);
    assert_eq!(mesh.primitives()[0].indices.len(), 54);
    assert_eq!(mesh.primitives()[1].indices.len(), 18);
    assert!(
        mesh.primitives()
            .iter()
            .all(|primitive| primitive.material == MeshMaterial::default())
    );
    let migrated = encode(
        &asset.id,
        asset.kind,
        Mesh::SCHEMA_VERSION,
        &asset.dependencies,
        &mesh.encode_payload(),
    )?;
    let migrated = Asset::decode(&migrated)?;
    assert_eq!(migrated.id, asset.id);
    assert!(migrated.dependencies_match(&asset.dependencies));
    assert_eq!(Mesh::decode(&migrated)?, mesh);
    Ok(())
}

#[test]
fn authored_tangent_payload_preserves_mixed_channels_and_rejects_malformed_data() -> Result<()> {
    let asset = Asset::decode(include_bytes!(
        "../../../../projects/showcase/assets/mesh/beacon.zasset"
    ))?;
    let mesh = || Mesh::decode(&asset);
    let geometry = mesh()?.encode_payload();
    let count = mesh()?.primitives()[0].vertices.len();
    let mut channel = vec![[1.0, 0.0, 0.0, -1.0]; count];
    channel[1] = [0.0, 0.9996, 0.0, 1.0];
    let with_tangents = mesh()?.with_authored_tangents(vec![Some(channel.clone()), None])?;
    let version = Mesh::AUTHORED_TANGENTS_SCHEMA_VERSION;
    let decode = |payload: &[u8]| {
        let bytes = encode(&asset.id, AssetKind::Mesh, version, &[], payload)?;
        Mesh::decode(&Asset::decode(&bytes)?)
    };

    let payload = with_tangents.encode_payload();
    let channel_offset = size_of::<u16>() + geometry.len();
    assert_eq!(with_tangents.schema_version(), version);
    assert_eq!(&payload[..2], &Mesh::SCHEMA_VERSION.to_le_bytes());
    assert_eq!(&payload[2..channel_offset], geometry);
    assert_eq!(payload[channel_offset], 1);
    assert_eq!(
        payload[channel_offset + 1 + count * size_of::<[f32; 4]>()],
        0
    );
    let decoded = decode(&payload)?;
    assert_eq!(decoded, with_tangents);
    assert_eq!(decoded.authored_tangents(0), Some(channel.as_slice()));
    assert_eq!(decoded.authored_tangents(1), None);
    assert_eq!(decoded.authored_tangents(2), None);
    assert_eq!(decoded.encode_payload(), payload);

    assert!(mesh()?.with_authored_tangents(vec![]).is_err());
    assert!(mesh()?.with_authored_tangents(vec![None, None]).is_err());
    assert!(
        mesh()?
            .with_authored_tangents(vec![Some(vec![[1.0, 0.0, 0.0, 1.0]]), None])
            .is_err()
    );
    assert!(decode(&payload[..payload.len() - 2]).is_err());
    assert!(decode(&[&payload[..channel_offset], &[0, 0]].concat()).is_err());
    for contained in [
        1,
        Mesh::SIDEDNESS_SCHEMA_VERSION,
        Mesh::LOD_SCHEMA_VERSION,
        version,
    ] {
        let mut malformed = payload.clone();
        malformed[..2].copy_from_slice(&contained.to_le_bytes());
        assert!(decode(&malformed).is_err());
    }
    let mut malformed = payload.clone();
    malformed[channel_offset] = 2;
    assert!(
        decode(&malformed)
            .unwrap_err()
            .to_string()
            .contains("tangent channel flag")
    );
    let stride = size_of::<f32>();
    for (component, invalid) in [(0, 0.0_f32), (0, f32::NAN), (0, f32::INFINITY), (3, 0.9996)] {
        let mut channel = channel.clone();
        channel[0][component] = invalid;
        assert!(
            mesh()?
                .with_authored_tangents(vec![Some(channel), None])
                .is_err()
        );
        let mut malformed = payload.clone();
        let start = channel_offset + 1 + component * stride;
        malformed[start..start + stride].copy_from_slice(&invalid.to_le_bytes());
        assert!(decode(&malformed).is_err());
    }
    Ok(())
}
