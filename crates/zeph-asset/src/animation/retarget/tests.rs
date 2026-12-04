use std::f32::consts::FRAC_PI_2;

use super::*;
use crate::{MeshMaterial, MeshVertex, SkinPose, SkinVertex};

mod contact;
mod profile;

fn joint(parent: Option<u16>, position: Vec3, rotation: Quat, scale: Vec3) -> SkeletonJoint {
    SkeletonJoint {
        parent,
        rest: JointTransform {
            translation: position.to_array(),
            rotation: rotation.to_array(),
            scale: scale.to_array(),
        },
    }
}

fn key(time: f32, joint: SkeletonJoint) -> JointKeyframe {
    JointKeyframe {
        time,
        transform: joint.rest,
    }
}

fn skin(
    joints: &[(SkeletonJoint, &str)],
    duration: f32,
    tracks: Vec<Vec<JointKeyframe>>,
) -> SkinAsset {
    let vertices = [Vec3::ZERO, Vec3::X, Vec3::Y].map(|position| vertex(position, 0));
    skin_with_vertices(joints, duration, tracks, vertices.into())
}

fn vertex(position: Vec3, joint: u16) -> SkinVertex {
    SkinVertex {
        vertex: MeshVertex {
            position: position.to_array(),
            normal: Vec3::Z.to_array(),
            uv: [0.0; 2],
            color: [1.0; 4],
        },
        joints: [joint; 4],
        weights: [1.0, 0.0, 0.0, 0.0],
    }
}

fn skin_with_vertices(
    joints: &[(SkeletonJoint, &str)],
    duration: f32,
    tracks: Vec<Vec<JointKeyframe>>,
    vertices: Vec<SkinVertex>,
) -> SkinAsset {
    let indices = (0..vertices.len() as u32).collect();
    let skeleton: Vec<_> = joints.iter().map(|(joint, _)| *joint).collect();
    let binds = super::super::inverse_bind(&skeleton).unwrap();
    SkinAsset::new_imported(
        skeleton,
        vec![AnimationClip { duration, tracks }],
        vertices,
        indices,
        MeshMaterial::default(),
        binds
            .iter()
            .map(|bind| bind.as_mat4().to_cols_array_2d())
            .collect(),
        vec!["Move".into()],
    )
    .unwrap()
    .with_joint_names(
        joints
            .iter()
            .map(|(_, name)| Some((*name).into()))
            .collect(),
    )
    .unwrap()
}

fn recipe(joints: &[(&str, &str)]) -> RetargetClipRecipe {
    RetargetClipRecipe {
        source_clip: "Move".into(),
        name: "Baked Move".into(),
        joints: joints
            .iter()
            .map(|&(source, target)| RetargetJointMapping {
                source: source.into(),
                target: target.into(),
            })
            .collect(),
        translation: None,
        alignment_yaw_degrees: 0.0,
        ground_contact: None,
    }
}

#[test]
fn retarget_bakes_ancestor_rotation_through_mismatched_target_hierarchy() -> Result<()> {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let driver = joint(Some(0), Vec3::Y, Quat::IDENTITY, Vec3::ONE);
    let donor_wrist = joint(
        Some(1),
        Vec3::Y,
        Quat::from_rotation_y(FRAC_PI_2),
        Vec3::ONE,
    );
    let unmapped = joint(Some(0), Vec3::Y, Quat::IDENTITY, Vec3::new(1.0, 2.0, 1.0));
    let root_end = joint(
        None,
        Vec3::ZERO,
        Quat::from_rotation_z(FRAC_PI_2),
        Vec3::ONE,
    );
    let driver_end = joint(
        Some(0),
        Vec3::Y,
        Quat::from_rotation_x(FRAC_PI_2),
        Vec3::ONE,
    );
    let wrist_end = joint(
        Some(1),
        Vec3::Y * 5.0,
        Quat::from_rotation_y(FRAC_PI_2),
        Vec3::ONE,
    );
    let donor = skin(
        &[
            (root, "Donor root"),
            (driver, "Driver"),
            (donor_wrist, "Donor wrist"),
            (unmapped, "Unmapped"),
        ],
        0.95,
        vec![
            vec![key(0.0, root), key(0.95, root_end)],
            vec![key(0.0, driver), key(0.37, driver_end)],
            vec![key(0.0, donor_wrist), key(0.95, wrist_end)],
            vec![],
        ],
    );
    let helper = joint(
        Some(0),
        Vec3::Y,
        Quat::from_rotation_y(FRAC_PI_2),
        Vec3::ONE,
    );
    let wrist = joint(
        Some(1),
        Vec3::Y,
        Quat::from_rotation_z(FRAC_PI_2),
        Vec3::ONE,
    );
    let target = skin(
        &[(root, "Root"), (helper, "Helper"), (wrist, "Wrist")],
        1.0,
        vec![vec![]; 3],
    );
    let original = target.clips()[0].clone();
    let original_vertices = target.vertices().to_vec();
    let original_hash = target.skeleton_hash;
    let recipe = recipe(&[("Donor wrist", "Wrist"), ("Donor root", "Root")]);
    let clip = target.retarget_clip(&donor, &recipe)?;
    assert_eq!(clip.duration, 0.95);
    assert!(clip.tracks[1].is_empty());
    assert!(clip.tracks[2].iter().any(|key| key.time == 0.37));
    assert!(clip.tracks[2].iter().any(|key| key.time == 0.5));
    assert_eq!(clip.tracks[2].last().unwrap().time, 0.95);
    assert!(
        clip.tracks[2]
            .iter()
            .all(|key| key.transform.translation == wrist.rest.translation)
    );
    let target = target.with_appended_clips([(recipe.name, clip)])?;
    assert_eq!(target.clip_name(0), Some("Move"));
    assert_eq!(target.clip_name(1), Some("Baked Move"));
    assert_eq!(target.clips()[0], original);
    assert_eq!(target.vertices(), original_vertices.as_slice());
    assert_eq!(target.skeleton_hash, original_hash);
    let mut pose = SkinPose::default();
    target.sample_pose(0, 0.0, false, &mut pose)?;
    let rest = pose.joint_transform(2).unwrap();
    target.sample_pose(1, 0.0, false, &mut pose)?;
    assert!(pose.joint_transform(2).unwrap().abs_diff_eq(rest, 1e-5));
    target.sample_pose(1, 0.95, false, &mut pose)?;
    let helper = pose.joint_transform(1).unwrap().transform_vector3(Vec3::X);
    let wrist = pose.joint_transform(2).unwrap().transform_vector3(Vec3::X);
    assert!(helper.abs_diff_eq(Vec3::NEG_Z, 1e-5), "{helper:?}");
    assert!(wrist.abs_diff_eq(Vec3::Z, 1e-5), "{wrist:?}");
    Ok(())
}

#[test]
fn retarget_aligns_scaled_model_displacement_beneath_an_animated_parent() -> Result<()> {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::splat(0.5));
    let pivot = joint(Some(0), Vec3::Y, Quat::IDENTITY, Vec3::ONE);
    let driver = joint(Some(0), Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let root_end = joint(None, 4.0 * Vec3::X, Quat::IDENTITY, Vec3::splat(0.5));
    let pivot_end = joint(Some(0), Vec3::Y + 4.0 * Vec3::X, Quat::IDENTITY, Vec3::ONE);
    let driver_end = joint(
        Some(0),
        Vec3::ZERO,
        Quat::from_rotation_z(FRAC_PI_2),
        Vec3::ONE,
    );
    let donor = skin(
        &[(root, "Root"), (pivot, "Pivot"), (driver, "Driver")],
        1.0,
        vec![
            vec![key(0.0, root), key(1.0, root_end)],
            vec![key(0.0, pivot), key(1.0, pivot_end)],
            vec![key(0.0, driver), key(1.0, driver_end)],
        ],
    );
    let parent = joint(None, 3.0 * Vec3::X, Quat::IDENTITY, Vec3::splat(2.0));
    let target = skin(
        &[(parent, "Parent"), (pivot, "Pelvis")],
        1.0,
        vec![vec![]; 2],
    );
    let mut recipe = recipe(&[("Driver", "Parent")]);
    recipe.alignment_yaw_degrees = 90.0;
    recipe.translation = Some(RetargetTranslation {
        source: "Pivot".into(),
        target: "Pelvis".into(),
        scale: 0.5,
    });
    let clip = target.retarget_clip(&donor, &recipe)?;
    let final_pelvis = clip.tracks[1].last().unwrap().transform;
    assert!(Vec3::from_array(final_pelvis.translation).abs_diff_eq(-0.5 * Vec3::Y, 1e-5));
    let target = target.with_appended_clips([(recipe.name, clip)])?;
    let mut pose = SkinPose::default();
    target.sample_pose(1, 1.0, false, &mut pose)?;
    let actual = pose.joint_position(1).unwrap();
    assert!(
        actual.abs_diff_eq(3.0 * Vec3::X - Vec3::Z, 1e-5),
        "{actual:?}"
    );
    Ok(())
}

#[test]
fn retarget_reports_ambiguous_mappings_rest_issues_and_no_effect() {
    let root = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
    let child = joint(Some(0), Vec3::Y, Quat::IDENTITY, Vec3::ONE);
    let target = skin(&[(root, "A"), (child, "B")], 1.0, vec![vec![]; 2]);
    let donor = skin(&[(root, "A"), (child, "A")], 1.0, vec![vec![]; 2]);
    let bad = |donor: &SkinAsset, config: &RetargetClipRecipe, reason: &str| {
        let error = target.retarget_clip(donor, config).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    };
    bad(&donor, &recipe(&[("A", "B")]), "is ambiguous");
    bad(&donor, &recipe(&[("C", "B")]), "was not found");
    let donor = skin(&[(root, "A"), (child, "B")], 1.0, vec![vec![]; 2]);
    bad(
        &donor,
        &recipe(&[("A", "A"), ("B", "A")]),
        "mapped more than once",
    );
    bad(
        &donor,
        &recipe(&[("A", "A"), ("A", "B")]),
        "mapped more than once",
    );
    bad(&donor, &recipe(&[("A", "B")]), "produces no motion");
    let nonuniform = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::new(1.0, 2.0, 1.0));
    let donor = skin(&[(nonuniform, "A"), (child, "B")], 1.0, vec![vec![]; 2]);
    bad(&donor, &recipe(&[("B", "B")]), "non-uniform rest scale");
    let scaled = joint(None, Vec3::ZERO, Quat::IDENTITY, Vec3::splat(2.0));
    let donor = skin(
        &[(root, "A"), (child, "B")],
        1.0,
        vec![vec![key(1.0, scaled)], vec![]],
    );
    bad(
        &donor,
        &recipe(&[("B", "B")]),
        "changes scale relative to rest",
    );
    let donor = skin(&[(root, "A"), (child, "B")], 601.0, vec![vec![]; 2]);
    bad(
        &donor,
        &recipe(&[("B", "B")]),
        "exceeds the bake sample limit",
    );
}
