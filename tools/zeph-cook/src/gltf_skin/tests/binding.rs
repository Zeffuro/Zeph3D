use zeph_asset::{Dependency, DependencyKind, content_hash};

use super::*;
use crate::gltf_skin::bind_clips;

fn named_fixture() -> Fixture {
    let mut fixture = Fixture::new();
    for (node, name) in ["Mesh", "Root", "Hip", "Ankle"].into_iter().enumerate() {
        fixture.document["nodes"][node]["name"] = name.into();
    }
    fixture.document["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "name": "Knee" }));
    fixture.document["nodes"][2]["children"] = json!([3, 4]);
    fixture.document["materials"][0]["doubleSided"] = true.into();
    fixture.document["skins"][0]["joints"] = json!([3, 1, 4]);
    fixture.document["skins"][0]["inverseBindMatrices"] = 10.into();
    fixture.floats(
        3,
        "MAT4",
        [[-3.0, -3.0, 0.0], [-3.0, 0.0, 0.0], [-3.0, -2.0, 0.0]]
            .into_iter()
            .flat_map(|translation| Mat4::from_translation(translation.into()).to_cols_array()),
    );
    fixture.document["buffers"][0]["byteLength"] = fixture.buffer.len().into();
    fixture
}

fn donor_fixture() -> Fixture {
    let mut fixture = named_fixture();
    fixture.document["nodes"][2]["children"] = json!([4, 3]);
    fixture.document["nodes"][1]["rotation"] = json!([0, 0, 0, -1]);
    fixture.document["materials"][0]["pbrMetallicRoughness"]["roughnessFactor"] = 0.75.into();
    let mut clip = fixture.document["animations"][0].clone();
    clip["name"] = "Second Clip – Knee".into();
    for channel in clip["channels"].as_array_mut().unwrap() {
        channel["target"]["node"] = 4.into();
    }
    fixture.document["animations"]
        .as_array_mut()
        .unwrap()
        .push(clip);
    fixture
}

fn make_target(directory: &Path) -> Result<(std::path::PathBuf, Vec<u8>)> {
    let source = named_fixture().write_gltf(directory)?;
    let bytes = animation::cook(&source, &AssetId::parse("animation/base-rig")?)?;
    let asset = Asset::decode(&bytes)?;
    let mut dependencies = asset.dependencies.clone();
    dependencies.push(Dependency {
        kind: DependencyKind::Asset,
        id: AssetId::parse("texture/base-material")?,
        hash: [71; 32],
    });
    let bytes = encode(
        &asset.id,
        asset.kind,
        asset.schema_version,
        &dependencies,
        asset.payload,
    )?;
    let target = directory.join("target.zasset");
    fs::write(&target, &bytes)?;
    Ok((target, bytes))
}

#[test]
fn bind_clips_remaps_mesh_cooked_and_animation_only_donors_in_target_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (target, original_bytes) = make_target(dir.path())?;
    let original = Asset::decode(&original_bytes)?;
    let original_skin = SkinAsset::decode(&original)?;
    assert!(original_skin.surfaces().is_some());
    let donor = donor_fixture();
    let donor_glb = donor.write_glb(dir.path())?;
    let donor_asset = dir.path().join("donor.zasset");
    let donor_bytes = animation::cook(&donor_glb, &AssetId::parse("animation/donor-rig")?)?;
    let donor_skin = SkinAsset::decode(&Asset::decode(&donor_bytes)?)?;
    assert_ne!(donor_skin.surfaces(), original_skin.surfaces());
    fs::write(&donor_asset, &donor_bytes)?;
    let mut animation_only = donor.clone();
    for field in ["scene", "scenes", "skins", "meshes", "materials"] {
        animation_only
            .document
            .as_object_mut()
            .unwrap()
            .remove(field);
    }
    animation_only.document["nodes"][0] = json!({ "name": "Unrelated Node" });
    let animation_only = animation_only.write_gltf(dir.path())?;
    let id = AssetId::parse("animation/extended-rig")?;
    let mut expected: Option<Vec<u8>> = None;
    for path in [&donor_glb, &donor_asset, &animation_only] {
        let bytes = bind_clips(path, &id, &target)?;
        let asset = Asset::decode(&bytes)?;
        let skin = SkinAsset::decode(&asset)?;
        assert_eq!(asset.id, id);
        assert_eq!(skin.clips().len(), 2);
        assert_eq!(skin.clip_name(0), Some("Offset TRS"));
        assert_eq!(skin.clip_name(1), Some("Second Clip – Knee"));
        assert_eq!(skin.clips()[0], original_skin.clips()[0]);
        assert_eq!(skin.joints(), original_skin.joints());
        assert_eq!(skin.joint_name(2), Some("Ankle"));
        assert_eq!(skin.joint_name(3), Some("Knee"));
        assert_eq!(skin.vertices(), original_skin.vertices());
        assert_eq!(skin.indices(), original_skin.indices());
        assert_eq!(skin.material(), original_skin.material());
        assert_eq!(skin.surfaces(), original_skin.surfaces());
        assert!(skin.clips()[1].tracks[2].is_empty());
        assert!(!skin.clips()[1].tracks[3].is_empty());
        let mut pose = SkinPose::default();
        original_skin.sample_pose(0, 2.0, false, &mut pose)?;
        skin.skin_vertices(&pose, &mut Vec::new())?;
        skin.sample_pose(1, 2.0, false, &mut pose)?;
        assert_eq!(pose.joint_position(3).unwrap().to_array(), [4.0, 3.0, 0.0]);
        assert!(
            asset.dependencies.contains(
                original
                    .dependencies
                    .iter()
                    .find(|dep| dep.kind == DependencyKind::Asset)
                    .unwrap()
            )
        );
        let inputs: Vec<_> = asset
            .dependencies
            .iter()
            .filter(|dep| dep.kind == DependencyKind::Source)
            .collect();
        assert_eq!(inputs.len(), if path == &animation_only { 3 } else { 2 });
        assert!(inputs.iter().all(|dep| {
            dep.id
                .as_str()
                .starts_with(SkinAsset::BOUND_CLIP_PROVENANCE_PREFIX)
        }));
        assert!(
            inputs
                .iter()
                .any(|dep| dep.hash == content_hash(&original_bytes))
        );
        if let Some(expected) = &expected {
            assert_eq!(asset.payload, expected.as_slice());
        } else {
            expected = Some(asset.payload.to_vec());
        }
    }
    assert_eq!(fs::read(target)?, original_bytes);
    assert_eq!(fs::read(donor_asset)?, donor_bytes);
    Ok(())
}

#[test]
fn bind_clips_rejects_incompatible_rest_hierarchy_and_ambiguous_names() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (target, original_bytes) = make_target(dir.path())?;
    let id = AssetId::parse("animation/extended-rig")?;
    for (node, property, value, expected) in [
        (
            3,
            "translation",
            json!([0, 1.01, 0]),
            "local rest transform",
        ),
        (3, "name", json!("Knee"), "duplicated"),
        (3, "children", json!([4]), "different parent"),
        (3, "name", json!("Unknown"), "absent from the target"),
    ] {
        let mut donor = donor_fixture();
        donor.document["nodes"][node][property] = value;
        if property == "children" {
            donor.document["nodes"][2]["children"] = json!([3]);
        }
        let donor = donor.write_glb(dir.path())?;
        let error = bind_clips(&donor, &id, &target).unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.contains("Incompatible skeleton") && message.contains(expected),
            "{message}"
        );
        if property == "translation" {
            let cooked = animation::cook(&donor, &AssetId::parse("animation/donor-rig")?)?;
            let donor = dir.path().join("donor.zasset");
            fs::write(&donor, cooked)?;
            let error = bind_clips(&donor, &id, &target).unwrap_err();
            let message = format!("{error:#}");
            assert!(
                message.contains("Incompatible skeleton") && message.contains(expected),
                "{message}"
            );
        }
    }
    assert_eq!(fs::read(target)?, original_bytes);
    Ok(())
}

#[test]
fn bind_clips_preserves_existing_clip_names_and_refuses_unsafe_partial_transfer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (target, original_bytes) = make_target(dir.path())?;
    let id = AssetId::parse("animation/extended-rig")?;
    let duplicate = named_fixture().write_glb(dir.path())?;
    let error = bind_clips(&duplicate, &id, &target).unwrap_err();
    assert!(error.to_string().contains("no new clips"));

    let mut empty = named_fixture();
    empty.document["animations"] = json!([]);
    let empty = empty.write_glb(dir.path())?;
    let error = bind_clips(&empty, &id, &target).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no clips that animate the target rig")
    );

    let cooked_empty = dir.path().join("empty.zasset");
    fs::write(
        &cooked_empty,
        animation::cook(&empty, &AssetId::parse("anim/static")?)?,
    )?;
    assert!(
        bind_clips(&cooked_empty, &id, &target)
            .unwrap_err()
            .to_string()
            .contains("no clips that animate")
    );

    let mut conflict = donor_fixture();
    conflict.document["animations"][1]["name"] = "Offset TRS".into();
    let donor = conflict.write_glb(dir.path())?;
    let error = bind_clips(&donor, &id, &target).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("already exists with different animation")
    );

    let mut extra = donor_fixture();
    let channel = json!({ "sampler": 0, "target": { "node": 0, "path": "translation" } });
    extra.document["animations"][1]["channels"]
        .as_array_mut()
        .unwrap()
        .push(channel.clone());
    let mesh_animated = extra.write_glb(dir.path())?;
    assert!(bind_clips(&mesh_animated, &id, &target).is_ok());

    extra.document["nodes"][0] = json!({ "name": "Mystery bone" });
    extra.document["skins"] = json!([]);
    let unknown_node = extra.write_glb(dir.path())?;
    let error = bind_clips(&unknown_node, &id, &target).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("outside the compatible skeleton")
    );
    assert_eq!(fs::read(target)?, original_bytes);
    Ok(())
}
