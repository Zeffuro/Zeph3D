mod binding;
mod materials;

use std::{fs, path::Path};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use zeph_asset::{Asset, MeshMaterial, SkinPose};

use super::*;
use crate::animation;

#[derive(Clone)]
struct Fixture {
    document: Value,
    buffer: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let mut fixture = Self {
            document: json!({
                "asset": { "version": "2.0" },
                "scene": 0,
                "scenes": [{ "nodes": [1, 0] }],
                "nodes": [
                    { "mesh": 0, "skin": 0, "translation": [100, 0, 0] },
                    { "children": [2], "translation": [3, 0, 0] },
                    { "children": [3], "translation": [0, 2, 0] },
                    { "translation": [0, 1, 0] }
                ],
                "skins": [{ "joints": [3, 1], "skeleton": 1, "inverseBindMatrices": 3 }],
                "meshes": [{ "primitives": [{
                    "attributes": { "POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2 },
                    "material": 0
                }] }],
                "materials": [{ "pbrMetallicRoughness": {
                    "metallicFactor": 0.25, "roughnessFactor": 0.5,
                    "baseColorFactor": [0.5, 0.25, 0.75, 0.2]
                } }],
                "animations": [{
                    "name": "Offset TRS",
                    "channels": [
                        { "sampler": 0, "target": { "node": 3, "path": "translation" } },
                        { "sampler": 1, "target": { "node": 3, "path": "scale" } },
                        { "sampler": 2, "target": { "node": 3, "path": "rotation" } }
                    ],
                    "samplers": [
                        { "input": 4, "output": 5 },
                        { "input": 6, "output": 7 },
                        { "input": 8, "output": 9 }
                    ]
                }],
                "accessors": [],
                "bufferViews": []
            }),
            buffer: Vec::new(),
        };
        let inverse_binds = [[-3.0, -3.0, 0.0], [-3.0, 0.0, 0.0]]
            .map(|translation| Mat4::from_translation(translation.into()).to_cols_array());
        fixture.floats(3, "VEC3", [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        fixture.document["accessors"][0]["min"] = json!([0, 0, 0]);
        fixture.document["accessors"][0]["max"] = json!([1, 1, 0]);
        fixture.accessor(5121, 3, "VEC4", [0, 1, 0, 0].repeat(3));
        fixture.accessor(5121, 3, "VEC4", [255, 0, 0, 0].repeat(3));
        fixture.document["accessors"][2]["normalized"] = true.into();
        fixture.floats(2, "MAT4", inverse_binds.into_iter().flatten());
        fixture.times([1.0, 3.0]);
        fixture.floats(2, "VEC3", [0.0, 1.0, 0.0, 2.0, 1.0, 0.0]);
        fixture.times([0.0, 2.0]);
        fixture.floats(2, "VEC3", [1.0, 1.0, 1.0, 3.0, 3.0, 3.0]);
        fixture.times([2.0, 3.0]);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        fixture.floats(2, "VEC4", [0.0, 0.0, 0.0, 1.0, 0.0, half, 0.0, half]);
        fixture.document["buffers"] =
            json!([{ "byteLength": fixture.buffer.len(), "uri": "skin.bin" }]);
        fixture
    }

    fn times(&mut self, values: [f32; 2]) {
        let index = self.document["accessors"].as_array().unwrap().len();
        self.floats(2, "SCALAR", values);
        self.document["accessors"][index]["min"] = json!([values[0]]);
        self.document["accessors"][index]["max"] = json!([values[1]]);
    }

    fn floats(&mut self, count: usize, shape: &str, values: impl IntoIterator<Item = f32>) {
        self.accessor(
            5126,
            count,
            shape,
            values.into_iter().flat_map(f32::to_le_bytes).collect(),
        );
    }

    fn accessor(&mut self, component: u32, count: usize, shape: &str, bytes: Vec<u8>) {
        let views = self.document["bufferViews"].as_array_mut().unwrap();
        let index = views.len();
        views.push(json!({
            "buffer": 0, "byteOffset": self.buffer.len(), "byteLength": bytes.len()
        }));
        self.buffer.extend(bytes);
        self.document["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "bufferView": index, "componentType": component, "count": count, "type": shape }));
    }

    fn write_gltf(&self, directory: &Path) -> Result<std::path::PathBuf> {
        let source = directory.join("skin.gltf");
        fs::write(&source, serde_json::to_vec(&self.document)?)?;
        fs::write(directory.join("skin.bin"), &self.buffer)?;
        Ok(source)
    }

    fn write_glb(&self, directory: &Path) -> Result<std::path::PathBuf> {
        let source = directory.join("skin.glb");
        let mut document = self.document.clone();
        document["buffers"][0]
            .as_object_mut()
            .unwrap()
            .remove("uri");
        let mut json = serde_json::to_vec(&document)?;
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + json.len() + self.buffer.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(*b"JSON");
        bytes.extend(json);
        bytes.extend((self.buffer.len() as u32).to_le_bytes());
        bytes.extend(*b"BIN\0");
        bytes.extend(&self.buffer);
        fs::write(&source, bytes)?;
        Ok(source)
    }
}

#[test]
fn gltf_single_key_pose_imports_as_a_constant_clip() -> Result<()> {
    let mut fixture = Fixture::new();
    fixture.document["animations"][0]["channels"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    fixture.document["animations"][0]["samplers"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    fixture.document["accessors"][4]["count"] = 1.into();
    fixture.document["accessors"][4]["min"] = json!([0]);
    fixture.document["accessors"][4]["max"] = json!([0]);
    fixture.document["accessors"][5]["count"] = 1.into();
    let offset = fixture.document["bufferViews"][4]["byteOffset"]
        .as_u64()
        .unwrap() as usize;
    fixture.buffer[offset..offset + 4].copy_from_slice(&0.0_f32.to_le_bytes());
    let directory = tempfile::tempdir()?;
    let path = fixture.write_glb(directory.path())?;
    let bytes = cook(&path, &AssetId::parse("anim/pose")?)?;
    let skin = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    let [clip] = skin.clips() else {
        panic!("expected one pose")
    };
    assert_eq!(clip.duration, 1.0 / 60.0);
    assert_eq!(clip.tracks[2].len(), 1);
    assert_eq!(clip.tracks[2][0].time, 0.0);
    Ok(())
}

#[test]
fn gltf_shared_skin_preserves_primitives_from_separate_mesh_nodes() -> Result<()> {
    let mut fixture = Fixture::new();
    fixture.document["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "mesh": 1, "skin": 0, "translation": [-100, 0, 0]
        }));
    fixture.document["scenes"][0]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!(4));
    let mut mesh = fixture.document["meshes"][0].clone();
    mesh["primitives"][0]["material"] = json!(1);
    fixture.document["meshes"]
        .as_array_mut()
        .unwrap()
        .push(mesh);
    fixture.document["materials"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "pbrMetallicRoughness": {"metallicFactor": 0.1, "roughnessFactor": 0.8}
        }));
    let dir = tempfile::tempdir()?;
    let path = fixture.write_gltf(dir.path())?;
    let id = AssetId::parse("anim/shared-skin")?;
    let bytes = animation::cook(&path, &id)?;
    let skin = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    assert_eq!(skin.vertices().len(), 6);
    assert_eq!(skin.indices(), &[0, 1, 2, 3, 4, 5]);
    assert_eq!(skin.joints().len(), 3);
    assert_eq!(skin.clips().len(), 1);
    let surfaces = skin.surfaces().unwrap();
    assert_eq!(surfaces.primitives.len(), 2);
    assert_ne!(
        surfaces.primitives[0].material,
        surfaces.primitives[1].material
    );
    for (first, second) in skin.vertices()[..3].iter().zip(&skin.vertices()[3..]) {
        assert_eq!(first.vertex.position, second.vertex.position);
        assert_eq!(first.joints, second.joints);
    }

    let other_skin = fixture.document["skins"][0].clone();
    fixture.document["skins"]
        .as_array_mut()
        .unwrap()
        .push(other_skin);
    fixture.document["nodes"][4]["skin"] = json!(1);
    let error = animation::cook(&fixture.write_gltf(dir.path())?, &id).unwrap_err();
    assert!(format!("{error:#}").contains("must share one skin"));
    Ok(())
}

#[test]
fn gltf_and_glb_preserve_joint_slots_bind_matrices_and_independent_key_times() -> Result<()> {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir()?;
    let gltf = fixture.write_gltf(directory.path())?;
    let glb = fixture.write_glb(directory.path())?;
    let id = AssetId::parse("animation/test-skin")?;
    let external = animation::cook(&gltf, &id)?;
    assert_eq!(external, animation::cook(&gltf, &id)?);
    let bundled = animation::cook(&glb, &id)?;
    let external = Asset::decode(&external)?;
    let bundled = Asset::decode(&bundled)?;
    assert_eq!(external.schema_version, SkinAsset::IMPORTED_SCHEMA_VERSION);
    assert_eq!(external.dependencies.len(), 2);
    assert_eq!(bundled.dependencies.len(), 1);
    assert_eq!(external.payload, bundled.payload);
    let skin = SkinAsset::decode(&external)?;
    assert_eq!(skin.clip_name(0), Some("Offset TRS"));
    assert_eq!(skin.joint_name(0), None);
    assert_eq!(
        skin.joints()
            .iter()
            .map(|joint| joint.parent)
            .collect::<Vec<_>>(),
        [None, Some(0), Some(1)]
    );
    assert_eq!(skin.vertices()[0].joints, [2, 0, 2, 2]);
    assert_eq!(skin.vertices()[0].vertex.color, [0.5, 0.25, 0.75, 1.0]);
    assert_eq!(
        skin.material(),
        MeshMaterial {
            metallic: 0.25,
            roughness: 0.5
        }
    );
    let clip = &skin.clips()[0];
    assert_eq!(clip.duration, 3.0);
    assert!(clip.tracks[0].is_empty() && clip.tracks[1].is_empty());
    assert_eq!(
        clip.tracks[2]
            .iter()
            .map(|key| key.time)
            .collect::<Vec<_>>(),
        [0.0, 1.0, 2.0, 3.0]
    );
    assert_eq!(clip.tracks[2][2].transform.translation, [1.0, 1.0, 0.0]);
    assert_eq!(clip.tracks[2][3].transform.scale, [3.0; 3]);
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    for (time, expected) in [
        (0.0, [0.0; 3]),
        (0.5, [-1.5, -1.5, 0.0]),
        (2.0, [-5.0, -6.0, 0.0]),
    ] {
        skin.sample_pose(0, time, false, &mut pose)?;
        skin.skin_vertices(&pose, &mut vertices)?;
        assert_eq!(vertices[0].position, expected);
    }
    let mut changed = fixture;
    changed.buffer[0..4].copy_from_slice(&0.25_f32.to_le_bytes());
    changed.write_gltf(directory.path())?;
    let changed = animation::cook(&gltf, &id)?;
    let changed = Asset::decode(&changed)?;
    let document_dependency = |asset: &Asset<'_>| {
        asset
            .dependencies
            .iter()
            .find(|dependency| dependency.id.as_str().ends_with("/document"))
            .unwrap()
            .hash
    };
    assert_eq!(
        document_dependency(&changed),
        document_dependency(&external)
    );
    assert!(!changed.dependencies_match(&external.dependencies));
    Ok(())
}

#[test]
fn gltf_and_glb_preserve_names_in_projected_joint_order_after_recook() -> Result<()> {
    let mut fixture = Fixture::new();
    fixture.document["nodes"][0]["name"] = "Mesh outside skeleton".into();
    fixture.document["nodes"][1]["name"] = "Joint – 左".into();
    fixture.document["nodes"][3]["name"] = "Joint – 左".into();
    let directory = tempfile::tempdir()?;
    let gltf = fixture.write_gltf(directory.path())?;
    let glb = fixture.write_glb(directory.path())?;
    let id = AssetId::parse("animation/named-joints")?;
    let external = animation::cook(&gltf, &id)?;
    let external = Asset::decode(&external)?;
    let bundled = animation::cook(&glb, &id)?;
    let bundled = Asset::decode(&bundled)?;
    assert_eq!(
        external.schema_version,
        SkinAsset::JOINT_NAMES_SCHEMA_VERSION
    );
    assert_eq!(external.schema_version, bundled.schema_version);
    assert_eq!(external.payload, bundled.payload);
    let skin = SkinAsset::decode(&external)?;
    assert_eq!(skin.joint_name(0), Some("Joint – 左"));
    assert_eq!(skin.joint_name(1), None);
    assert_eq!(skin.joint_name(2), Some("Joint – 左"));
    assert_eq!(skin.joint_name(3), None);
    assert_eq!(skin.vertices()[0].joints, [2, 0, 2, 2]);
    assert_eq!(skin.encode_payload(), external.payload);

    let mut embedded = fixture.document.clone();
    embedded["buffers"][0]["uri"] = format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(&fixture.buffer)
    )
    .into();
    let embedded_path = directory.path().join("embedded.gltf");
    fs::write(&embedded_path, serde_json::to_vec(&embedded)?)?;
    let embedded = animation::cook(&embedded_path, &id)?;
    assert_eq!(Asset::decode(&embedded)?.payload, external.payload);

    fixture.document["nodes"][2]["name"] = "Retained ancestor".into();
    fixture.document["nodes"][3]["name"] = "Ankle".into();
    fixture.write_gltf(directory.path())?;
    let changed = animation::cook(&gltf, &id)?;
    let changed = Asset::decode(&changed)?;
    assert!(!changed.dependencies_match(&external.dependencies));
    let skin = SkinAsset::decode(&changed)?;
    assert_eq!(skin.joint_name(1), Some("Retained ancestor"));
    assert_eq!(skin.joint_name(2), Some("Ankle"));

    fixture.document["nodes"][2]["name"] = "x".repeat(SkinAsset::MAX_JOINT_NAME_BYTES + 1).into();
    fixture.write_gltf(directory.path())?;
    let bytes = animation::cook(&gltf, &id)?;
    let skin = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    assert_eq!(skin.joint_name(1), None);
    assert_eq!(skin.joint_name(2), Some("Ankle"));
    Ok(())
}

#[test]
fn missing_inverse_binds_are_identity_in_the_rest_clip() -> Result<()> {
    let mut fixture = Fixture::new();
    fixture
        .document
        .as_object_mut()
        .unwrap()
        .remove("animations");
    fixture.document["skins"][0]
        .as_object_mut()
        .unwrap()
        .remove("inverseBindMatrices");
    let directory = tempfile::tempdir()?;
    let gltf = fixture.write_gltf(directory.path())?;
    let bytes = animation::cook(&gltf, &AssetId::parse("animation/test-skin")?)?;
    let skin = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    assert_eq!(skin.clip_name(0), Some("Rest"));
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    assert_eq!(vertices[0].position, [3.0, 3.0, 0.0]);
    Ok(())
}

#[test]
fn rejects_invalid_skin_data_before_encoding() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let id = AssetId::parse("animation/test-skin")?;
    let rejects = |fixture: Fixture, message: &str| -> Result<()> {
        let source = fixture.write_gltf(directory.path())?;
        let error = format!("{:#}", animation::cook(&source, &id).unwrap_err());
        assert!(error.contains(message), "expected {message:?} in {error:?}");
        Ok(())
    };
    let mut fixture = Fixture::new();
    fixture.document["accessors"][1]["count"] = u64::MAX.into();
    rejects(fixture, "accessor exceeds its buffer view")?;
    let mut fixture = Fixture::new();
    fixture.buffer[36] = 2;
    rejects(fixture, "outside the skin joint list")?;
    let mut fixture = Fixture::new();
    fixture.buffer[48] = 0;
    rejects(fixture, "zero total weight")?;
    let mut fixture = Fixture::new();
    fixture.document["accessors"][3]["count"] = 1.into();
    rejects(fixture, "matrix count is shorter")?;
    let mut fixture = Fixture::new();
    fixture.document["animations"][0]["samplers"][0]["interpolation"] = "STEP".into();
    rejects(fixture, "only LINEAR")?;
    let mut fixture = Fixture::new();
    let offset = fixture.document["bufferViews"][4]["byteOffset"]
        .as_u64()
        .unwrap() as usize;
    fixture.buffer[offset..offset + 4].copy_from_slice(&3.0_f32.to_le_bytes());
    rejects(fixture, "strictly increasing")?;
    let mut fixture = Fixture::new();
    fixture.document["animations"][0]["channels"][0]["target"]["node"] = 9999.into();
    rejects(fixture, "unknown glTF animation target node")?;
    let mut fixture = Fixture::new();
    fixture.document["animations"][0]["channels"][1]["target"]["path"] = "translation".into();
    rejects(fixture, "repeats Translation")?;
    let mut fixture = Fixture::new();
    for channel in fixture.document["animations"][0]["channels"]
        .as_array_mut()
        .unwrap()
    {
        channel["target"]["node"] = 0.into();
    }
    rejects(fixture, "do not target the selected skin hierarchy")?;
    let mut fixture = Fixture::new();
    fixture.document["nodes"][2]["children"] = json!([1, 3]);
    rejects(fixture, "cycle or shared node")?;
    Ok(())
}
