use std::collections::BTreeMap;

use super::*;
use crate::{
    ImportedAlphaMode, ImportedMagFilter, ImportedMaterial, ImportedMinFilter, ImportedSampler,
    ImportedWrap, MeshMaterials, MeshSidedness, MeshUvSets, Reader, Texture, embedded_texture_id,
};

const NAMES: [&str; 2] = ["Sweep", "Rest"];
const SECTION_START: usize = 24 + 2 * (42 + 64) + 2 + NAMES[0].len() + NAMES[1].len();
const FIRST_PRIMITIVE: usize = SECTION_START + 8;
const SECOND_PRIMITIVE: usize = FIRST_PRIMITIVE + 18 + 5 + 3 * 8;

fn imported() -> Result<SkinAsset> {
    let mut source = fixture();
    source.vertices.extend_from_within(..);
    source.indices.extend([3, 4, 5]);
    SkinAsset::new_imported(
        source.joints,
        source.clips,
        source.vertices,
        source.indices,
        source.material,
        vec![Mat4::IDENTITY.to_cols_array_2d(); 2],
        NAMES.map(str::to_owned).to_vec(),
    )
}

fn surfaces() -> Result<SkinSurfaces> {
    let normal =
        Texture::from_ktx2(include_bytes!("../../../tests/fixtures/odd-rgba.ktx2").to_vec())?;
    let id = embedded_texture_id(normal.ktx2());
    Ok(SkinSurfaces {
        primitives: vec![
            SkinPrimitive {
                vertex_count: 3,
                index_count: 3,
                material: MeshMaterial {
                    metallic: 0.25,
                    roughness: 0.45,
                },
                sidedness: MeshSidedness::Double,
                uv_sets: Some(MeshUvSets {
                    bindings: [0, 0, 1, 0, 0],
                    additional: vec![vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]],
                }),
            },
            SkinPrimitive {
                vertex_count: 3,
                index_count: 3,
                material: MeshMaterial::default(),
                sidedness: MeshSidedness::Front,
                uv_sets: None,
            },
        ],
        materials: Some(MeshMaterials {
            primitive_materials: vec![Some(0), None],
            materials: vec![ImportedMaterial {
                name: Some("Signal Coat".into()),
                base_color: [1.0; 4],
                metallic: 0.25,
                roughness: 0.45,
                base_color_texture: None,
                metallic_roughness_texture: None,
                normal_texture: Some(id.clone()),
                normal_scale: 0.75,
                occlusion_texture: None,
                occlusion_strength: 1.0,
                emissive: [0.0; 3],
                emissive_texture: None,
                alpha_mode: ImportedAlphaMode::Blend,
                alpha_cutoff: 0.5,
                samplers: [
                    None,
                    None,
                    Some(ImportedSampler {
                        wrap_u: ImportedWrap::Repeat,
                        wrap_v: ImportedWrap::MirrorRepeat,
                        mag_filter: ImportedMagFilter::Linear,
                        min_filter: ImportedMinFilter::NearestMipmapLinear,
                    }),
                    None,
                    None,
                ],
            }],
            textures: BTreeMap::from([(id, normal)]),
        }),
    })
}

fn decode(payload: &[u8]) -> Result<SkinAsset> {
    let bytes = encode(
        &AssetId::parse("anim/textured")?,
        AssetKind::Animation,
        SkinAsset::SURFACES_SCHEMA_VERSION,
        &[],
        payload,
    )?;
    SkinAsset::decode(&Asset::decode(&bytes)?)
}

#[test]
fn v3_surfaces_roundtrip_with_an_identical_v2_core() -> Result<()> {
    let base = imported()?;
    assert_eq!(base.schema_version(), SkinAsset::IMPORTED_SCHEMA_VERSION);
    assert!(base.surfaces().is_none());
    let core = base.encode_payload();
    let textured = base.with_surfaces(surfaces()?)?;
    assert_eq!(
        textured.schema_version(),
        SkinAsset::SURFACES_SCHEMA_VERSION
    );
    let payload = textured.encode_payload();
    let section_length = Reader(&payload[SECTION_START..]).u32()? as usize;
    let section_end = SECTION_START + 4 + section_length;
    assert_eq!(
        [&payload[..SECTION_START], &payload[section_end..]].concat(),
        core
    );
    let loaded = decode(&payload)?;
    assert_eq!(loaded, textured);
    assert_eq!(loaded.encode_payload(), payload);
    assert_eq!(loaded.clip_name(1), Some("Rest"));
    assert_eq!(loaded.joint_name(0), None);
    let mut sidedness_only = surfaces()?;
    sidedness_only.materials = None;
    sidedness_only.primitives[0].uv_sets = None;
    let sidedness_only = imported()?.with_surfaces(sidedness_only)?;
    assert_eq!(decode(&sidedness_only.encode_payload())?, sidedness_only);
    Ok(())
}

#[test]
fn joint_name_metadata_rejects_invalid_lengths_and_payloads() -> Result<()> {
    let boundary = "x".repeat(SkinAsset::MAX_JOINT_NAME_BYTES);
    let skin = imported()?.with_joint_names(vec![None, Some(boundary.clone())])?;
    let decode_named = |payload: &[u8]| {
        let bytes = encode(
            &AssetId::parse("anim/joint-names")?,
            AssetKind::Animation,
            SkinAsset::JOINT_NAMES_SCHEMA_VERSION,
            &[],
            payload,
        )?;
        SkinAsset::decode(&Asset::decode(&bytes)?)
    };
    let payload = skin.encode_payload();
    assert_eq!(
        decode_named(&payload)?.joint_name(1),
        Some(boundary.as_str())
    );
    assert!(imported()?.with_joint_names(vec![None]).is_err());
    assert!(
        imported()?
            .with_joint_names(vec![None, Some(boundary + "x")])
            .is_err()
    );

    let mut malformed = payload.clone();
    malformed[SECTION_START + 2] = 0xff;
    assert!(decode_named(&malformed).is_err());
    assert!(decode_named(&payload[..SECTION_START + 2]).is_err());

    malformed = payload;
    malformed[SECTION_START + 2 + SkinAsset::MAX_JOINT_NAME_BYTES] = 2;
    assert!(
        decode_named(&malformed)
            .unwrap_err()
            .to_string()
            .contains("surfaces flag")
    );
    Ok(())
}

#[test]
fn rejects_malformed_surface_sections_and_primitive_partitions() -> Result<()> {
    let payload = imported()?.with_surfaces(surfaces()?)?.encode_payload();
    let section_length = Reader(&payload[SECTION_START..]).u32()?;
    for (offset, value, message) in [
        (SECTION_START, u32::MAX, "surfaces size"),
        (
            SECTION_START,
            section_length + 1,
            "unexpected data after animation surfaces",
        ),
        (SECTION_START + 4, 0, "primitive count"),
        (FIRST_PRIMITIVE, 7, "exceeds the vertex buffer"),
        (SECOND_PRIMITIVE + 4, 4, "indexed triangles"),
        (SECOND_PRIMITIVE + 4, 6, "exceeds the index buffer"),
        (SECOND_PRIMITIVE + 8, f32::NAN.to_bits(), "metallic factor"),
        (payload.len() - 12, 0, "outside its vertex span"),
    ] {
        let mut malformed = payload.clone();
        malformed[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(
            decode(&malformed)
                .unwrap_err()
                .to_string()
                .contains(message)
        );
    }
    for (offset, value, message) in [
        (FIRST_PRIMITIVE + 16, 3, "sidedness"),
        (FIRST_PRIMITIVE + 17, 5, "too many additional"),
        (FIRST_PRIMITIVE + 18 + 2, 2, "UV set bindings"),
        (SECOND_PRIMITIVE + 18, 2, "table flag"),
    ] {
        let mut malformed = payload.clone();
        malformed[offset] = value;
        assert!(
            decode(&malformed)
                .unwrap_err()
                .to_string()
                .contains(message)
        );
    }
    let mut incomplete = payload.clone();
    incomplete[SECOND_PRIMITIVE..SECOND_PRIMITIVE + 4].copy_from_slice(&2_u32.to_le_bytes());
    let final_index = incomplete.len() - 4;
    incomplete[final_index..].copy_from_slice(&3_u32.to_le_bytes());
    assert!(
        decode(&incomplete)
            .unwrap_err()
            .to_string()
            .contains("partition the mesh buffers")
    );
    let mut wrong_role = payload;
    wrong_role.swap(FIRST_PRIMITIVE + 18 + 2, FIRST_PRIMITIVE + 18 + 3);
    assert!(
        decode(&wrong_role)
            .unwrap_err()
            .to_string()
            .contains("requires a texture binding")
    );
    assert!(fixture().with_surfaces(surfaces()?).is_err());
    let mut wrong_slot = surfaces()?;
    wrong_slot.materials.as_mut().unwrap().primitive_materials[0] = Some(1);
    assert!(
        imported()?
            .with_surfaces(wrong_slot)
            .unwrap_err()
            .to_string()
            .contains("material slots")
    );
    Ok(())
}
