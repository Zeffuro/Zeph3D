use anyhow::Result;
use glam::{Quat, Vec3};

use super::{SkinAsset, SkinPose};
use crate::animation::{AnimationClip, JointKeyframe, JointTransform, SkeletonJoint, SkinVertex};
use crate::{MeshMaterial, MeshVertex};

const CHAIN: [usize; 3] = [1, 2, 3];
const OTHER_CHAIN: [usize; 3] = [5, 6, 7];

fn fixture(lower_length: f32) -> (SkinAsset, Quat) {
    let joint = |parent, translation: Vec3| SkeletonJoint {
        parent,
        rest: JointTransform {
            translation: translation.to_array(),
            ..JointTransform::default()
        },
    };
    let joints = vec![
        joint(None, Vec3::ZERO),
        joint(Some(0), Vec3::new(0.0, 2.0, 0.0)),
        joint(Some(1), Vec3::NEG_Y),
        joint(Some(2), Vec3::NEG_Y * lower_length),
        joint(Some(3), Vec3::Z * 0.4),
        joint(Some(0), Vec3::new(1.0, 2.0, 0.0)),
        joint(Some(5), Vec3::NEG_Y),
        joint(Some(6), Vec3::NEG_Y),
        joint(None, Vec3::X * 2.0),
    ];
    let ankle_rotation = Quat::from_rotation_y(0.6) * Quat::from_rotation_x(0.2);
    let mut tracks = vec![vec![]; joints.len()];
    tracks[3].push(JointKeyframe {
        time: 0.0,
        transform: JointTransform {
            rotation: ankle_rotation.to_array(),
            ..joints[3].rest
        },
    });
    let vertices = [Vec3::ZERO, Vec3::X, Vec3::Y].map(|position| SkinVertex {
        vertex: MeshVertex {
            position: position.to_array(),
            normal: Vec3::Z.to_array(),
            uv: [0.0; 2],
            color: [1.0; 4],
        },
        joints: [3, 0, 0, 0],
        weights: [1.0, 0.0, 0.0, 0.0],
    });
    let skin = SkinAsset::new(
        joints,
        vec![AnimationClip {
            duration: 1.0,
            tracks,
        }],
        vertices.into(),
        vec![0, 1, 2],
        MeshMaterial::default(),
    )
    .unwrap();
    (skin, ankle_rotation)
}

fn close(actual: Vec3, expected: Vec3) {
    assert!(
        actual.abs_diff_eq(expected, 1e-5),
        "{actual:?} != {expected:?}"
    );
}

fn position(pose: &SkinPose, joint: usize) -> Vec3 {
    pose.joint_position(joint).unwrap()
}

fn check_lengths(pose: &SkinPose, [hip, knee, ankle]: [usize; 3], lower_length: f32) {
    assert!((position(pose, hip).distance(position(pose, knee)) - 1.0).abs() < 1e-5);
    assert!((position(pose, knee).distance(position(pose, ankle)) - lower_length).abs() < 1e-5);
}

#[test]
fn leg_ik_reaches_the_ankle_and_rotates_animated_foot_geometry() -> Result<()> {
    let (skin, animated_foot) = fixture(1.0);
    let mut pose = SkinPose::default();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    let before = pose.palette().to_vec();
    let target = Vec3::new(0.2, 0.4, 0.1);
    let ground_up = Vec3::new(0.3, 0.9, 0.1).normalize();
    skin.apply_leg_ik(&mut pose, CHAIN, target, Vec3::Z, ground_up, 1.0)?;
    close(position(&pose, 3), target);
    check_lengths(&pose, CHAIN, 1.0);
    assert!(position(&pose, 2).z > 0.4);
    assert_eq!(&pose.palette()[5..], &before[5..]);

    let foot = Quat::from_rotation_arc(Vec3::Y, ground_up) * animated_foot;
    close(position(&pose, 4), target + foot * (Vec3::Z * 0.4));
    let mut vertices = Vec::new();
    skin.skin_vertices(&pose, &mut vertices)?;
    close(vertices[0].position.into(), target);
    close(vertices[0].normal.into(), foot * Vec3::Z);
    Ok(())
}

#[test]
fn leg_ik_clamps_both_reach_limits_and_preserves_lengths_when_blended() -> Result<()> {
    let (skin, _) = fixture(0.75);
    let mut pose = SkinPose::default();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    let before = pose.palette().to_vec();
    let target = Vec3::new(100.0, 2.0, 0.0);
    skin.apply_leg_ik(&mut pose, CHAIN, target, Vec3::ZERO, Vec3::Y, 0.0)?;
    assert_eq!(pose.palette(), before);
    skin.apply_leg_ik(&mut pose, CHAIN, target, Vec3::ZERO, Vec3::Y, 0.4)?;
    check_lengths(&pose, CHAIN, 0.75);
    assert!((0.0..1.75).contains(&position(&pose, 3).x));

    skin.sample_pose(0, 0.0, false, &mut pose)?;
    skin.apply_leg_ik(&mut pose, CHAIN, target, Vec3::ZERO, Vec3::Y, 1.0)?;
    close(position(&pose, 3), Vec3::new(1.75, 2.0, 0.0));
    check_lengths(&pose, CHAIN, 0.75);
    let target = Vec3::new(0.1, 2.0, 0.0);
    skin.apply_leg_ik(&mut pose, CHAIN, target, Vec3::X, Vec3::Y, 1.0)?;
    close(position(&pose, 3), Vec3::new(0.25, 2.0, 0.0));
    check_lengths(&pose, CHAIN, 0.75);
    Ok(())
}

#[test]
fn leg_ik_handles_a_straight_pose_and_independent_legs_after_pelvis_translation() -> Result<()> {
    let (skin, _) = fixture(1.0);
    let mut pose = SkinPose::default();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    let before: Vec<_> = (0..skin.joints().len())
        .map(|index| position(&pose, index))
        .collect();
    let offset = Vec3::new(0.05, -0.2, 0.1);
    skin.translate_pose_joint(&mut pose, 0, offset)?;
    for (index, &original) in before[..8].iter().enumerate() {
        close(position(&pose, index), original + offset);
    }
    assert_eq!(position(&pose, 8), before[8]);
    assert_eq!(skin.rest_joint_position(4), Some(Vec3::Z * 0.4));
    assert_eq!(skin.rest_joint_position(9), None);

    let target = position(&pose, 1) - Vec3::Y * 1.5;
    skin.apply_leg_ik(&mut pose, CHAIN, target, Vec3::NEG_Y, Vec3::Y, 1.0)?;
    close(position(&pose, 3), target);
    check_lengths(&pose, CHAIN, 1.0);
    let left = pose.palette()[1..=4].to_vec();
    let target = position(&pose, 5) - Vec3::Y * 1.6;
    skin.apply_leg_ik(&mut pose, OTHER_CHAIN, target, Vec3::Z, Vec3::Y, 1.0)?;
    close(position(&pose, 7), target);
    check_lengths(&pose, OTHER_CHAIN, 1.0);
    assert_eq!(&pose.palette()[1..=4], &left);
    Ok(())
}

#[test]
fn leg_ik_leaves_degenerate_or_rejected_poses_unchanged() -> Result<()> {
    let (skin, _) = fixture(0.0);
    let mut pose = SkinPose::default();
    assert!(skin.translate_pose_joint(&mut pose, 0, Vec3::Y).is_err());
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    let before = pose.palette().to_vec();
    skin.apply_leg_ik(&mut pose, CHAIN, Vec3::ONE, Vec3::Z, Vec3::Y, 1.0)?;
    assert!(
        skin.apply_leg_ik(&mut pose, [1, 2, 2], Vec3::ONE, Vec3::Z, Vec3::Y, 1.0)
            .is_err()
    );
    assert!(
        skin.apply_leg_ik(&mut pose, CHAIN, Vec3::NAN, Vec3::Z, Vec3::Y, 1.0)
            .is_err()
    );
    assert!(
        skin.apply_leg_ik(&mut pose, CHAIN, Vec3::ONE, Vec3::Z, Vec3::Y, f32::NAN)
            .is_err()
    );
    assert_eq!(pose.palette(), before);

    skin.translate_pose_joint(&mut pose, 0, Vec3::X * f32::MAX)?;
    let before = pose.palette().to_vec();
    assert!(
        skin.translate_pose_joint(&mut pose, 0, Vec3::X * f32::MAX)
            .is_err()
    );
    assert_eq!(pose.palette(), before);
    assert_eq!(position(&pose, 0).x, f32::MAX);
    Ok(())
}
