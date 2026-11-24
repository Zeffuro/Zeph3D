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
