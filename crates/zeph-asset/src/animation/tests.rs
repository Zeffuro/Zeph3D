use glam::{Quat, Vec3};

use super::*;
use crate::{Asset, AssetId, AssetKind, Dependency, DependencyKind, encode};

fn key(time: f32, translation: [f32; 3], rotation: Quat) -> JointKeyframe {
    JointKeyframe {
        time,
        transform: JointTransform {
            translation,
            rotation: rotation.to_array(),
            ..JointTransform::default()
        },
    }
}

fn fixture() -> SkinAsset {
    let child_translation = [0.0, 1.0, 0.0];
    let joints = vec![
        SkeletonJoint {
            parent: None,
            rest: JointTransform::default(),
        },
        SkeletonJoint {
            parent: Some(0),
            rest: JointTransform {
                translation: child_translation,
                ..JointTransform::default()
            },
        },
    ];
    let clips = vec![
        AnimationClip {
            duration: 2.0,
            tracks: vec![
                vec![
                    key(0.0, [0.0; 3], Quat::IDENTITY),
                    key(2.0, [2.0, 0.0, 0.0], Quat::IDENTITY),
                ],
                vec![
                    key(0.0, child_translation, Quat::IDENTITY),
                    key(
                        2.0,
                        child_translation,
                        -Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                    ),
                ],
            ],
        },
        AnimationClip {
            duration: 2.0,
            tracks: vec![vec![], vec![]],
        },
    ];
    let vertices = [[1.0, 1.0, 0.0], [1.0, 2.0, 0.0], [1.0, 1.0, 1.0]].map(|position| SkinVertex {
        vertex: MeshVertex {
            position,
            normal: [1.0, 0.0, 0.0],
            uv: [0.5, 0.25],
            color: [0.3, 0.4, 0.5, 1.0],
        },
        joints: [1, 0, 0, 0],
        weights: [0.75, 0.25, 0.0, 0.0],
    });
    SkinAsset::new(
        joints,
        clips,
        vertices.to_vec(),
        vec![0, 1, 2],
        MeshMaterial::default(),
    )
    .unwrap()
}

fn close(actual: [f32; 3], expected: Vec3) {
    assert!(
        Vec3::from_array(actual).abs_diff_eq(expected, 1e-5),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn samples_hierarchy_shortest_rotation_weighted_skinning_and_loops() -> Result<()> {
    let skin = fixture();
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    skin.sample_pose(0, 1.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    let direction = Vec3::new(
        std::f32::consts::FRAC_1_SQRT_2,
        std::f32::consts::FRAC_1_SQRT_2,
        0.0,
    );
    let offset = direction * 0.75 + Vec3::X * 0.25;
    close(vertices[0].position, Vec3::new(1.0, 1.0, 0.0) + offset);
    close(vertices[0].normal, offset.normalize());
    assert_eq!(vertices[0].uv, skin.vertices()[0].vertex.uv);
    assert_eq!(vertices[0].color, skin.vertices()[0].vertex.color);

    let pointers = (pose.palette().as_ptr(), vertices.as_ptr());
    let halfway = vertices.clone();
    for time in [-1.0, 3.0] {
        skin.sample_pose(0, time, true, &mut pose)?;
        skin.skin_vertices(&pose, &mut vertices)?;
        assert_eq!(vertices, halfway);
        assert_eq!((pose.palette().as_ptr(), vertices.as_ptr()), pointers);
    }

    skin.sample_pose(0, 2.0, true, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    assert_eq!(vertices[0], skin.vertices()[0].vertex);
    skin.sample_pose(0, 99.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    close(vertices[0].position, Vec3::new(2.25, 1.75, 0.0));

    skin.sample_blended_pose((1, 0.0), (0, 2.0), 0.5, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    assert_eq!(vertices, halfway);
    Ok(())
}

#[test]
fn validates_asset_and_rejects_bad_runtime_state() -> Result<()> {
    let mut skin = fixture();
    let build = |skin: &SkinAsset| {
        SkinAsset::new(
            skin.joints.clone(),
            skin.clips.clone(),
            skin.vertices.clone(),
            skin.indices.clone(),
            skin.material,
        )
    };
    let mut malformed = fixture();
    malformed.joints[0].parent = Some(1);
    assert!(format!("{:#}", build(&malformed).unwrap_err()).contains("parent must precede"));
    malformed = fixture();
    malformed.joints[1].rest.scale = [1e-30; 3];
    assert!(
        build(&malformed)
            .unwrap_err()
            .to_string()
            .contains("hierarchy scale")
    );
    malformed = fixture();
    malformed.clips[0].tracks[0][1].time = 0.0;
    assert!(format!("{:#}", build(&malformed).unwrap_err()).contains("key times"));
    malformed = fixture();
    malformed.clips[0].tracks[0][1].transform.rotation = [0.0; 4];
    assert!(format!("{:#}", build(&malformed).unwrap_err()).contains("unit quaternion"));
    malformed = fixture();
    malformed.vertices[0].weights[0] = 0.1;
    assert!(format!("{:#}", build(&malformed).unwrap_err()).contains("sum to one"));
    malformed = fixture();
    malformed.vertices[1].joints[0] = 2;
    assert!(format!("{:#}", build(&malformed).unwrap_err()).contains("joint is out of range"));
    malformed = fixture();
    malformed.indices[0] = 3;
    assert!(
        build(&malformed)
            .unwrap_err()
            .to_string()
            .contains("index is outside")
    );

    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    assert!(skin.skin_vertices(&pose, &mut vertices).is_err());
    skin.sample_pose(1, 1.0, false, &mut pose)?;
    assert!(!pose.palette().is_empty());
    assert!(skin.sample_pose(99, 0.0, false, &mut pose).is_err());
    assert!(pose.palette().is_empty());
    assert!(skin.skin_vertices(&pose, &mut vertices).is_err());
    assert!(skin.sample_pose(0, f32::NAN, false, &mut pose).is_err());

    skin.clips[0].tracks[0][1].transform.scale = [f32::MAX; 3];
    assert!(
        build(&skin)
            .unwrap_err()
            .to_string()
            .contains("hierarchy scale")
    );
    assert!(pose.palette().is_empty());
    Ok(())
}

#[test]
fn weighted_normals_follow_the_same_linear_deformation_as_positions() -> Result<()> {
    let mut source = fixture();
    source.joints[1].parent = None;
    source.joints[1].rest = JointTransform::default();
    source.vertices[0].joints = [0, 1, 0, 0];
    source.vertices[0].weights = [0.5, 0.5, 0.0, 0.0];
    source.vertices[0].vertex.normal = [1.0, 1.0, 0.0];
    let frame = |scale, rotation| {
        vec![JointKeyframe {
            time: 0.0,
            transform: JointTransform {
                scale,
                rotation,
                ..JointTransform::default()
            },
        }]
    };
    let identity = Quat::IDENTITY.to_array();
    let rotate = Quat::from_rotation_y(std::f32::consts::PI).to_array();
    source.clips = vec![
        AnimationClip {
            duration: 1.0,
            tracks: vec![
                frame([2.0, 1.0, 1.0], identity),
                frame([1.0, 3.0, 1.0], identity),
            ],
        },
        AnimationClip {
            duration: 1.0,
            tracks: vec![frame([1.0; 3], identity), frame([1.0; 3], rotate)],
        },
    ];
    let skin = SkinAsset::new(
        source.joints,
        source.clips,
        source.vertices,
        source.indices,
        source.material,
    )?;
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    close(
        vertices[0].normal,
        Vec3::new(1.0 / 1.5, 0.5, 0.0).normalize(),
    );
    skin.sample_pose(1, 0.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    close(vertices[0].normal, Vec3::new(1.0, 1.0, 0.0).normalize());
    Ok(())
}

#[test]
fn skins_normals_through_inverse_transpose_and_requires_matching_rig() -> Result<()> {
    let mut skin = fixture();
    let base = fixture();
    skin.clips[0].tracks[0][1].transform.scale = [2.0, 1.0, 1.0];
    skin.joints[1].rest.translation[1] = 2.0;
    skin.vertices[0].weights = [0.0, 1.0, 0.0, 0.0];
    skin.vertices[0].vertex.normal = [1.0, 1.0, 0.0];
    let skin = SkinAsset::new(
        skin.joints,
        skin.clips,
        skin.vertices,
        skin.indices,
        skin.material,
    )?;
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    base.sample_pose(0, 2.0, false, &mut pose)?;
    assert!(skin.skin_vertices(&pose, &mut vertices).is_err());
    skin.sample_pose(0, 2.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    close(vertices[0].position, Vec3::new(4.0, 1.0, 0.0));
    close(vertices[0].normal, Vec3::new(0.5, 1.0, 0.0).normalize());
    Ok(())
}

#[test]
fn cooked_animation_roundtrips_and_rejects_corruption() -> Result<()> {
    let skin = fixture();
    let id = AssetId::parse("skin/rig")?;
    let source = Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse("source/rig")?,
        hash: [42; 32],
    };
    let wrap = |version, payload: &[u8]| {
        encode(
            &id,
            AssetKind::Animation,
            version,
            std::slice::from_ref(&source),
            payload,
        )
    };
    let payload = skin.encode_payload();
    let bytes = wrap(SkinAsset::SCHEMA_VERSION, &payload)?;
    let asset = Asset::decode(&bytes)?;
    assert_eq!(asset.id, id);
    assert_eq!(asset.dependencies, std::slice::from_ref(&source));
    let decoded = SkinAsset::decode(&asset)?;
    assert_eq!(decoded, skin);
    assert_eq!(decoded.encode_payload(), payload);

    let unsupported = wrap(SkinAsset::SCHEMA_VERSION + 1, &payload)?;
    assert!(
        SkinAsset::decode(&Asset::decode(&unsupported)?)
            .unwrap_err()
            .to_string()
            .contains("unsupported animation schema")
    );
    for length in [0, 12, 24, 108, payload.len() - 1] {
        let invalid = wrap(SkinAsset::SCHEMA_VERSION, &payload[..length])?;
        assert!(SkinAsset::decode(&Asset::decode(&invalid)?).is_err());
    }

    for offset in [0, 4, 8, 12, 112] {
        let mut malformed = payload.clone();
        malformed[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let invalid = wrap(SkinAsset::SCHEMA_VERSION, &malformed)?;
        assert!(SkinAsset::decode(&Asset::decode(&invalid)?).is_err());
    }
    Ok(())
}
