use glam::Mat4;

use super::*;
use crate::{Asset, AssetId, AssetKind, encode};

fn idle_rig(joints: &[(SkeletonJoint, &str)]) -> SkinAsset {
    skin(joints, 1.0, vec![vec![]; joints.len()])
}

fn hierarchy_rig(joints: &[(SkeletonJoint, Option<&str>)]) -> Result<SkinAsset> {
    SkinAsset::new_imported(
        joints.iter().map(|(joint, _)| *joint).collect(),
        vec![AnimationClip {
            duration: 1.0,
            tracks: vec![vec![]; joints.len()],
        }],
        [Vec3::ZERO, Vec3::X, Vec3::Y]
            .map(|position| vertex(position, 0))
            .into(),
        vec![0, 1, 2],
        MeshMaterial::default(),
        vec![Mat4::IDENTITY.to_cols_array_2d(); joints.len()],
        vec!["Move".into()],
    )?
    .with_joint_names(
        joints
            .iter()
            .map(|(_, name)| name.map(str::to_owned))
            .collect(),
    )
}

#[test]
fn retarget_rig_signature_is_stable_across_baked_clips_and_asset_ids() -> Result<()> {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let rotated = joint(
        None,
        Vec3::ZERO,
        Quat::from_rotation_y(FRAC_PI_2),
        Vec3::ONE,
    );
    let joints = [(root, "Hips")];
    let donor = skin(&joints, 1.0, vec![vec![key(0.0, root), key(1.0, rotated)]]);
    let target = idle_rig(&joints);
    let signature = target.retarget_rig_signature();
    assert_eq!(donor.retarget_rig_signature(), signature);

    let different_mesh = skin_with_vertices(
        &joints,
        1.0,
        vec![vec![]],
        [Vec3::ZERO, Vec3::X * 2.0, Vec3::Y]
            .map(|position| vertex(position, 0))
            .into(),
    );
    assert_eq!(different_mesh.retarget_rig_signature(), signature);

    let bake = recipe(&[("Hips", "Hips")]);
    let clip = target.retarget_clip(&donor, &bake)?;
    let baked = target.with_appended_clips([(bake.name.clone(), clip)])?;
    assert_eq!(baked.clips().len(), 2);
    let bytes = encode(
        &AssetId::parse("animation/baked")?,
        AssetKind::Animation,
        baked.schema_version(),
        &[],
        &baked.encode_payload(),
    )?;
    let reopened = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    assert_eq!(reopened.retarget_rig_signature(), signature);
    assert_eq!(reopened.clip_name(1), Some(bake.name.as_str()));
    Ok(())
}

#[test]
fn retarget_rig_signature_preserves_named_hierarchy_across_joint_order() -> Result<()> {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let mut helper = joint(Some(0), Vec3::X, Quat::IDENTITY, Vec3::ONE);
    let mut foot = joint(Some(1), Vec3::Y, Quat::IDENTITY, Vec3::ONE);
    let mut arm = joint(Some(0), Vec3::Z, Quat::IDENTITY, Vec3::ONE);
    let original = hierarchy_rig(&[
        (root, Some("Root")),
        (helper, None),
        (foot, Some("Foot")),
        (arm, Some("Arm")),
        (root, Some("Extra")),
    ])?;

    helper.parent = Some(1);
    foot.parent = Some(3);
    arm.parent = Some(1);
    let reordered_joints = [
        (root, Some("Extra")),
        (root, Some("Root")),
        (arm, Some("Arm")),
        (helper, None),
        (foot, Some("Foot")),
    ];
    let signature = original.retarget_rig_signature();
    assert_eq!(
        hierarchy_rig(&reordered_joints)?.retarget_rig_signature(),
        signature
    );

    let mut renamed = reordered_joints;
    renamed[3].1 = Some("Helper");
    assert_ne!(hierarchy_rig(&renamed)?.retarget_rig_signature(), signature);

    let mut changed_topology = reordered_joints;
    changed_topology[4].0.parent = Some(2);
    assert_ne!(
        hierarchy_rig(&changed_topology)?.retarget_rig_signature(),
        signature
    );
    let mut changed_rest = reordered_joints;
    changed_rest[3].0.rest.translation[0] += 0.125;
    assert_ne!(
        hierarchy_rig(&changed_rest)?.retarget_rig_signature(),
        signature
    );
    Ok(())
}

#[test]
fn retarget_rig_signature_detects_different_inverse_binds_with_identical_rest_pose() -> Result<()> {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let base = idle_rig(&[(root, "Hips")]);
    let changed_bind = SkinAsset::new_imported(
        base.joints().to_vec(),
        base.clips().to_vec(),
        base.vertices().to_vec(),
        base.indices().to_vec(),
        base.material(),
        vec![Mat4::from_translation(Vec3::X).to_cols_array_2d()],
        vec!["Move".into()],
    )?
    .with_joint_names(vec![Some("Hips".into())])?;
    assert_ne!(
        changed_bind.retarget_rig_signature(),
        base.retarget_rig_signature()
    );
    Ok(())
}

#[test]
fn retarget_profile_round_trips_mapping_without_clip_specific_fields() -> Result<()> {
    let profile = fixture_profile();
    profile.validate()?;
    let json = serde_json::to_value(&profile)?;
    let reopened: RetargetProfile = serde_json::from_value(json.clone())?;
    reopened.validate()?;
    assert_eq!(reopened, profile);
    for field in ["source_clip", "name", "ground_contact"] {
        let mut with_clip_field = json.clone();
        with_clip_field[field] = serde_json::Value::Null;
        assert!(serde_json::from_value::<RetargetProfile>(with_clip_field).is_err());
    }
    Ok(())
}

#[test]
fn retarget_profile_rejects_invalid_mapping_and_translation() {
    let cases: [fn(&mut RetargetProfile); _] = [
        |profile| profile.version += 1,
        |profile| profile.donor_rig = "A".repeat(64),
        |profile| profile.target_rig.truncate(63),
        |profile| profile.joints.clear(),
        |profile| profile.joints[1].source = " ".into(),
        |profile| profile.joints[1].source = "x".repeat(SkinAsset::MAX_JOINT_NAME_BYTES + 1),
        |profile| profile.joints[1].target = "Invalid\nJoint".into(),
        |profile| profile.joints[1].source = profile.joints[0].source.clone(),
        |profile| profile.joints[1].target = profile.joints[0].target.clone(),
        |profile| profile.translation.as_mut().unwrap().target = profile.joints[1].target.clone(),
        |profile| profile.translation.as_mut().unwrap().scale = 0.0,
        |profile| profile.translation.as_mut().unwrap().scale = -1.0,
        |profile| profile.translation.as_mut().unwrap().scale = f32::INFINITY,
        |profile| profile.alignment_yaw_degrees = f32::NAN,
    ];
    for (index, change) in cases.into_iter().enumerate() {
        let mut profile = fixture_profile();
        change(&mut profile);
        assert!(profile.validate().is_err(), "accepted invalid case {index}");
    }
}

fn fixture_profile() -> RetargetProfile {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let rig = idle_rig(&[(root, "Hips")]).retarget_rig_signature();
    RetargetProfile {
        version: RetargetProfile::VERSION,
        donor_rig: rig.clone(),
        target_rig: rig,
        joints: recipe(&[("Hips", "Pelvis"), ("Pied gauche", "Foot L")]).joints,
        translation: Some(RetargetTranslation {
            source: "Hips".into(),
            target: "Pelvis".into(),
            scale: 1.25,
        }),
        alignment_yaw_degrees: -90.0,
    }
}
