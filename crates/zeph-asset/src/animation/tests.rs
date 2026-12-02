mod surfaces;

use glam::{Mat3, Quat, Vec3};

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
fn layered_pose_applies_clamped_and_looping_clips_over_a_ground_blend() -> Result<()> {
    let skin = fixture();
    let mut pose = SkinPose::default();
    skin.sample_layered_pose(
        ([(0, 1.0), (1, 0.0)], 0.25),
        ([(0, 3.0, false), (0, 2.0, true)], 0.5),
        0.5,
        &mut pose,
    )?;
    let expected = Vec3::new(0.875, 0.0, 0.0);
    assert!(pose.joint_position(0).unwrap().abs_diff_eq(expected, 1e-6));
    assert!(
        pose.joint_position(1)
            .unwrap()
            .abs_diff_eq(expected + Vec3::Y, 1e-6)
    );
    Ok(())
}

#[test]
fn in_place_pose_keeps_root_origin_and_clamps_clip_phase() -> Result<()> {
    let mut skin = fixture();
    skin.joints[0].rest.translation = [-4.0, 0.0, 5.0];
    let root_start_rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let root_end_rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    skin.clips[0].tracks[0] = vec![
        key(0.25, [2.0, 1.0, -3.0], root_start_rotation),
        key(2.0, [7.0, 5.0, 8.0], root_end_rotation),
    ];
    skin.clips[0].tracks[0][1].transform.scale = [2.0, 3.0, 4.0];
    skin.clips[0].tracks[1][1].transform.translation = [1.0, 2.0, 1.0];
    let skin = SkinAsset::new(
        skin.joints,
        skin.clips,
        skin.vertices,
        skin.indices,
        skin.material,
    )?;
    let mut pose = SkinPose::default();
    for time in [-1.0, 0.0] {
        skin.sample_in_place_pose(0, time, 0, &mut pose)?;
        close(
            pose.joint_position(0).unwrap().to_array(),
            Vec3::new(2.0, 1.0, -3.0),
        );
        close(
            pose.joint_position(1).unwrap().to_array(),
            Vec3::new(2.0, 2.0, -3.0),
        );
    }
    skin.sample_in_place_pose(0, 1.125, 0, &mut pose)?;
    close(
        pose.joint_position(0).unwrap().to_array(),
        Vec3::new(2.0, 3.0, -3.0),
    );

    skin.sample_pose(0, 2.0, false, &mut pose)?;
    let regular_root = pose.joint_position(0).unwrap();
    let regular_offset = pose.joint_position(1).unwrap() - regular_root;
    close(regular_root.to_array(), Vec3::new(7.0, 5.0, 8.0));
    close(regular_offset.to_array(), Vec3::new(-6.0, 2.0, 4.0));
    let regular_child_linear = Mat3::from_mat4(pose.palette()[1]);

    for time in [2.0, 3.0] {
        skin.sample_in_place_pose(0, time, 0, &mut pose)?;
        let root = pose.joint_position(0).unwrap();
        let child = pose.joint_position(1).unwrap();
        close(root.to_array(), Vec3::new(2.0, 5.0, -3.0));
        close((child - root).to_array(), regular_offset);
        assert_eq!(Mat3::from_mat4(pose.palette()[1]), regular_child_linear);

        skin.sample_in_place_pose_with_fixed_root_rotation(0, time, 0, &mut pose)?;
        let root = pose.joint_position(0).unwrap();
        let child = pose.joint_position(1).unwrap();
        close(root.to_array(), Vec3::new(2.0, 5.0, -3.0));
        close((child - root).to_array(), Vec3::new(4.0, 6.0, -2.0));
        close(
            pose.palette()[0].transform_vector3(Vec3::X).to_array(),
            Vec3::new(0.0, 0.0, -2.0),
        );
        close(
            pose.palette()[1].transform_vector3(Vec3::X).to_array(),
            Vec3::new(0.0, 3.0, 0.0),
        );
    }
    skin.sample_pose(1, 1.0, false, &mut pose)?;
    let rest = pose.palette().to_vec();
    skin.sample_in_place_pose(1, 1.0, 0, &mut pose)?;
    close(
        pose.joint_position(0).unwrap().to_array(),
        Vec3::new(-4.0, 0.0, 5.0),
    );
    assert_eq!(pose.palette(), rest);
    skin.sample_in_place_pose_with_fixed_root_rotation(1, 1.0, 0, &mut pose)?;
    assert_eq!(pose.palette(), rest);

    for root in [1, 2] {
        skin.sample_in_place_pose(0, 1.0, 0, &mut pose)?;
        assert!(skin.sample_in_place_pose(0, 1.0, root, &mut pose).is_err());
        assert!(pose.palette().is_empty());
        assert!(pose.joint_position(0).is_none());
        skin.sample_in_place_pose_with_fixed_root_rotation(0, 1.0, 0, &mut pose)?;
        assert!(
            skin.sample_in_place_pose_with_fixed_root_rotation(0, 1.0, root, &mut pose)
                .is_err()
        );
        assert!(pose.palette().is_empty());
        assert!(pose.joint_position(0).is_none());
    }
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
    source.vertices[1].weights = [0.0, 1.0, 0.0, 0.0];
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
    let mut frames = Vec::new();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    skin.skin_vertices(&pose, &mut vertices)?;
    close(
        vertices[0].normal,
        Vec3::new(1.0 / 1.5, 0.5, 0.0).normalize(),
    );
    let expected = vertices.clone();
    skin.skin_vertices_with_tangent_frames(&pose, &mut vertices, &mut frames)?;
    assert_eq!(vertices, expected);
    assert_eq!(frames.len(), vertices.len());
    assert_eq!(
        frames[0],
        SkinTangentFrame {
            linear: Mat3::from_diagonal(Vec3::new(1.5, 2.0, 1.0)),
            orientation: 1.0,
        }
    );
    assert_eq!(
        frames[1],
        SkinTangentFrame {
            linear: Mat3::from_diagonal(Vec3::new(2.0, 1.0, 1.0)),
            orientation: 1.0,
        }
    );
    skin.sample_pose(1, 0.0, false, &mut pose)?;
    skin.skin_vertices_with_tangent_frames(&pose, &mut vertices, &mut frames)?;
    close(vertices[0].normal, Vec3::new(1.0, 1.0, 0.0).normalize());
    assert_eq!(
        frames[0],
        SkinTangentFrame {
            linear: Mat3::IDENTITY,
            orientation: 1.0,
        }
    );
    Ok(())
}

#[test]
fn weighted_tangent_frames_preserve_reflected_handedness() -> Result<()> {
    let source = fixture();
    let joints = vec![
        SkeletonJoint {
            parent: None,
            rest: JointTransform::default(),
        };
        3
    ];
    let tracks = [Vec3::X, Vec3::Y, Vec3::Z]
        .map(|axis| {
            vec![key(
                0.0,
                [0.0; 3],
                Quat::from_xyzw(axis.x, axis.y, axis.z, 0.0),
            )]
        })
        .to_vec();
    let mut vertices = source.vertices;
    for vertex in &mut vertices {
        vertex.joints = [0, 1, 2, 0];
        vertex.weights = [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0, 0.0];
        vertex.vertex.normal = Vec3::Z.to_array();
    }
    let skin = SkinAsset::new(
        joints,
        vec![AnimationClip {
            duration: 1.0,
            tracks,
        }],
        vertices,
        source.indices,
        source.material,
    )?;
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    let mut frames = Vec::new();
    skin.sample_pose(0, 0.0, false, &mut pose)?;
    skin.skin_vertices_with_tangent_frames(&pose, &mut vertices, &mut frames)?;
    close(vertices[0].normal, -Vec3::Z);
    let frame = frames[0];
    assert_eq!(frame.orientation, -1.0);
    assert!(
        frame
            .linear
            .abs_diff_eq(Mat3::IDENTITY * (-1.0 / 3.0), 1e-6)
    );
    let tangent = (frame.linear * Vec3::X).normalize();
    let bitangent = Vec3::from_array(vertices[0].normal).cross(tangent) * frame.orientation;
    assert_eq!(bitangent, -Vec3::Y);
    let previous_vertices = vertices.clone();
    let previous_frames = frames.clone();
    assert!(
        skin.skin_vertices_with_tangent_frames(&SkinPose::default(), &mut vertices, &mut frames)
            .is_err()
    );
    assert_eq!(vertices, previous_vertices);
    assert_eq!(frames, previous_frames);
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

    let unsupported = wrap(SkinAsset::JOINT_NAMES_SCHEMA_VERSION + 1, &payload)?;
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

#[test]
fn imported_bind_matrices_and_clip_names_survive_cooking() -> Result<()> {
    let authored = fixture();
    let identity = Mat4::IDENTITY.to_cols_array_2d();
    let mut child_bind = identity;
    child_bind[3][0] = 0.5;
    let build = |bind, names| {
        SkinAsset::new_imported(
            authored.joints.clone(),
            authored.clips.clone(),
            authored.vertices.clone(),
            authored.indices.clone(),
            authored.material(),
            vec![identity, bind],
            names,
        )
    };
    let names = || vec!["Sweep".into(), "Rest – neutral".into()];
    let imported = build(child_bind, names())?;
    let id = AssetId::parse("anim/imported")?;
    let wrap = |payload: &[u8]| {
        encode(
            &id,
            AssetKind::Animation,
            imported.schema_version(),
            &[],
            payload,
        )
    };
    let payload = imported.encode_payload();
    let bytes = wrap(&payload)?;
    let loaded = SkinAsset::decode(&Asset::decode(&bytes)?)?;
    assert_eq!(loaded, imported);
    assert_eq!(loaded.encode_payload(), payload);
    assert_eq!(loaded.clip_name(1), Some("Rest – neutral"));
    assert_eq!(loaded.clip_name(2), None);
    assert_eq!(authored.clip_name(1), None);

    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    loaded.sample_pose(1, 0.0, false, &mut pose)?;
    loaded.skin_vertices(&pose, &mut vertices)?;
    close(vertices[0].position, Vec3::new(1.375, 1.75, 0.0));
    assert!(authored.skin_vertices(&pose, &mut vertices).is_err());
    assert!(
        build(identity, names())?
            .skin_vertices(&pose, &mut vertices)
            .is_err()
    );

    let mut malformed = child_bind;
    malformed[0][3] = 0.5;
    assert!(format!("{:#}", build(malformed, names()).unwrap_err()).contains("affine"));
    malformed = child_bind;
    malformed[2][2] = 0.0;
    assert!(format!("{:#}", build(malformed, names()).unwrap_err()).contains("invertible"));
    for bad_names in [
        vec!["Only one".into()],
        vec!["\t".into(), "Rest".into()],
        vec!["a".repeat(256), "Rest".into()],
    ] {
        assert!(build(child_bind, bad_names).is_err());
    }

    let mut invalid_utf8 = payload;
    let first_name = 24 + 2 * (42 + 64) + 1;
    invalid_utf8[first_name] = 0xff;
    let bytes = wrap(&invalid_utf8)?;
    assert!(SkinAsset::decode(&Asset::decode(&bytes)?).is_err());
    Ok(())
}
