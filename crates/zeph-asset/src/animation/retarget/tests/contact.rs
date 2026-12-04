use super::*;

fn rig() -> [(SkeletonJoint, &'static str); 10] {
    let at = |parent, p| joint(parent, p, Quat::IDENTITY, Vec3::ONE);
    [
        (at(None, Vec3::Y * 0.9), "Pelvis"),
        (at(Some(0), Vec3::X * -0.19), "Left hip"),
        (at(Some(1), Vec3::new(0.0, -0.43, 0.10)), "Left knee"),
        (at(Some(2), Vec3::new(0.0, -0.38, -0.10)), "Left ankle"),
        (at(Some(3), Vec3::new(0.0, -0.055, 0.10)), "Left toe"),
        (at(Some(0), Vec3::X * 0.19), "Right hip"),
        (at(Some(5), Vec3::new(0.0, -0.43, 0.10)), "Right knee"),
        (at(Some(6), Vec3::new(0.0, -0.38, -0.10)), "Right ankle"),
        (at(Some(7), Vec3::new(0.0, -0.055, 0.10)), "Right toe"),
        (at(Some(0), Vec3::Y * 0.3), "Spine"),
    ]
}

fn target() -> SkinAsset {
    let vertices = [(-0.19, 3, 4), (0.19, 7, 8)]
        .into_iter()
        .flat_map(|(x, ankle, toe)| {
            [
                vertex(Vec3::new(x, 0.0, -0.04), ankle),
                vertex(Vec3::new(x - 0.04, 0.0, 0.19), toe),
                vertex(Vec3::new(x + 0.04, 0.0, 0.19), toe),
            ]
        })
        .collect();
    skin_with_vertices(&rig(), 1.0, vec![vec![]; 10], vertices)
}

fn donor(looping: bool) -> SkinAsset {
    let joints = rig();
    let mut tracks = vec![vec![]; 10];
    for (index, rotation) in [
        (3, Quat::from_rotation_x(0.6)),
        (4, Quat::from_rotation_x(0.1)),
        (9, Quat::from_rotation_y(0.2)),
    ] {
        let rest = joints[index].0;
        let mut rotated = rest;
        rotated.rest.rotation = rotation.to_array();
        tracks[index] = vec![
            key(0.0, rest),
            key(0.30, rotated),
            key(0.56, rotated),
            key(0.95, if looping { rest } else { rotated }),
        ];
    }
    skin(&joints, 0.95, tracks)
}

fn grounded_recipe() -> RetargetClipRecipe {
    let mut recipe = recipe(&[
        ("Left ankle", "Left ankle"),
        ("Left toe", "Left toe"),
        ("Spine", "Spine"),
    ]);
    recipe.ground_contact = Some(RetargetGroundContact {
        pelvis: "Pelvis".into(),
        left: RetargetFootContact {
            ankle: "Left ankle".into(),
            stance: [0.18, 0.48],
        },
        right: RetargetFootContact {
            ankle: "Right ankle".into(),
            stance: [0.72, 0.10],
        },
        actor_travel_xz: [0.0, 0.24],
    });
    recipe
}

#[test]
fn retarget_ground_contact_uses_sole_and_preserves_pose_tracks_and_loop() -> Result<()> {
    let target = target();
    let donor = donor(true);
    let grounded = grounded_recipe();
    let raw = RetargetClipRecipe {
        ground_contact: None,
        ..grounded.clone()
    };
    let base = target.retarget_clip(&donor, &raw)?;
    let result = target.retarget_clip(&donor, &grounded)?;
    assert_eq!(base.duration, result.duration);
    assert_eq!(base.tracks[4], result.tracks[4]);
    assert_eq!(base.tracks[9], result.tracks[9]);
    for index in [1, 2, 5, 6, 7] {
        assert!(base.tracks[index].is_empty());
        assert!(!result.tracks[index].is_empty());
    }
    let target = target.with_appended_clips([("Raw".into(), base), (grounded.name, result)])?;
    let mut pose = SkinPose::default();
    let mut vertices = Vec::new();
    let mut raw_dip = 0.0_f32;
    let mut minimum = 0.0_f32;
    let mut anchors = [None; 2];
    let mut clear_swing = [0.0_f32; 2];
    let mut at_start = Vec::new();
    for sample in 0..=320 {
        let phase = sample as f32 / 320.0;
        let time = phase * 0.95;
        target.sample_pose(1, time, false, &mut pose)?;
        target.skin_vertices(&pose, &mut vertices)?;
        raw_dip = raw_dip.min(vertices.iter().map(|v| v.position[1]).fold(0.0, f32::min));
        let toe = pose.joint_transform(4).unwrap().transform_vector3(Vec3::Y);
        target.sample_pose(2, time, false, &mut pose)?;
        assert!(
            pose.joint_transform(4)
                .unwrap()
                .transform_vector3(Vec3::Y)
                .abs_diff_eq(toe, 0.002)
        );
        target.skin_vertices(&pose, &mut vertices)?;
        for (i, foot) in vertices.as_chunks::<3>().0.iter().enumerate() {
            let low = foot
                .iter()
                .map(|v| v.position[1])
                .fold(f32::INFINITY, f32::min);
            minimum = minimum.min(low);
            let inside = if i == 0 {
                (0.18..=0.48).contains(&phase)
            } else {
                !(0.10..0.72).contains(&phase)
            };
            if inside {
                assert!(low.abs() < 0.008, "{phase}: {low}");
                let center = foot
                    .iter()
                    .map(|v| Vec3::from_array(v.position))
                    .sum::<Vec3>()
                    / 3.0;
                let unwrapped = if i == 1 && phase < 0.72 {
                    phase + 1.0
                } else {
                    phase
                };
                let point = center.with_y(0.0) + Vec3::Z * (0.24 * unwrapped);
                let anchor: &mut Vec3 = anchors[i].get_or_insert(point);
                assert!(
                    point.distance(*anchor) < 0.008,
                    "{phase}: {point:?} vs {anchor:?}"
                );
            } else {
                clear_swing[i] = clear_swing[i].max(low);
            }
        }
        if sample == 0 {
            at_start = vertices.iter().map(|vertex| vertex.position).collect();
        } else if sample == 320 {
            for (vertex, start) in vertices.iter().zip(&at_start) {
                assert!(
                    Vec3::from_array(vertex.position).abs_diff_eq(Vec3::from_array(*start), 1e-5)
                );
            }
        }
    }
    assert!(raw_dip < -0.08 && minimum >= -0.003, "{raw_dip}, {minimum}");
    assert!(
        clear_swing.into_iter().all(|height| height > 0.025),
        "{clear_swing:?}"
    );
    Ok(())
}

#[test]
fn retarget_ground_contact_rejects_nonlooping_or_invalid_inputs() {
    let target = target();
    let recipe = grounded_recipe();
    let error = target.retarget_clip(&donor(false), &recipe).unwrap_err();
    assert!(error.to_string().contains("looping in-place"), "{error:#}");
    let looping = donor(true);
    let mut changed_toe = looping.clips()[0].clone();
    let toe_keys = &mut changed_toe.tracks[4];
    let rotation = toe_keys[toe_keys.len() - 2].transform.rotation;
    toe_keys.last_mut().unwrap().transform.rotation = rotation;
    let open_toe = looping
        .with_appended_clips([("Open toe".into(), changed_toe)])
        .unwrap();
    let recipe_with_open_toe = RetargetClipRecipe {
        source_clip: "Open toe".into(),
        ..recipe.clone()
    };
    let error = target
        .retarget_clip(&open_toe, &recipe_with_open_toe)
        .unwrap_err();
    assert!(
        error.to_string().contains("looping weighted boot geometry"),
        "{error:#}"
    );
    let mut recipe = recipe;
    let settings = recipe.ground_contact.as_mut().unwrap();
    settings.right.stance = [0.3, 0.3];
    let error = target.retarget_clip(&donor(true), &recipe).unwrap_err();
    assert!(
        format!("{error:#}").contains("distinct stance"),
        "{error:#}"
    );
    let settings = recipe.ground_contact.as_mut().unwrap();
    settings.right.stance = [0.6, 0.9];
    settings.right.ankle = settings.left.ankle.clone();
    let error = target.retarget_clip(&donor(true), &recipe).unwrap_err();
    assert!(error.to_string().contains("separate legs"), "{error:#}");
}
