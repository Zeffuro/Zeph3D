use super::*;

fn draft() -> (Mapping, Rig) {
    let target = Rig {
        signature: "a".repeat(64),
        joints: ["hips", "foot.l", "foot.r"].map(str::to_owned).into(),
    };
    let donor = Donor {
        rig: Rig {
            signature: "b".repeat(64),
            joints: ["pelvis", "foot_r", "foot_l"].map(str::to_owned).into(),
        },
        clips: ["Walk", "Run"].map(str::to_owned).into(),
    };
    let mapping = Mapping::new(donor, &target.joints);
    (mapping, target)
}

#[test]
fn retarget_profile_reuses_named_mapping_for_another_clip() {
    let (mut original, target) = draft();
    original.source = vec![Some(0), Some(1), None];
    original.translation = Some(0);
    original.scale = 0.75;
    original.yaw = -30.0;
    let profile = original.profile(&target);

    let (mut mapping, _) = draft();
    mapping.clip = 1;
    mapping.clip_filter = "run".to_owned();
    mapping.name = "My running clip".to_owned();
    mapping.donor.rig.joints.swap(1, 2);
    mapping.load_profile(&target, &profile).unwrap();
    assert_eq!(mapping.source, [Some(0), Some(2), None]);
    assert_eq!(mapping.profile(&target), profile);

    let recipe = mapping.recipe(&target.joints);
    assert_eq!(recipe.source_clip, "Run");
    assert_eq!(recipe.name, "My running clip");
    assert_eq!(mapping.clip_filter, "run");

    let profile = RetargetProfile {
        translation: None,
        ..profile
    };
    mapping.load_profile(&target, &profile).unwrap();
    assert_eq!(mapping.translation, None);
    assert_eq!(mapping.scale, 1.0);
}

#[test]
fn retarget_profile_rejection_keeps_the_whole_draft() {
    let (mut mapping, target) = draft();
    mapping.translation = Some(0);
    mapping.scale = 1.25;
    mapping.yaw = 90.0;
    let initial = mapping.recipe(&target.joints);
    let original = mapping.profile(&target);
    let mut invalid = original.clone();
    invalid.alignment_yaw_degrees = -45.0;
    invalid.joints[2].target = "missing target".to_owned();

    for (profile, diagnostic) in [
        (invalid, "Target joint"),
        (
            RetargetProfile {
                donor_rig: "c".repeat(64),
                ..original.clone()
            },
            "different donor rig",
        ),
        (
            RetargetProfile {
                target_rig: "c".repeat(64),
                ..original.clone()
            },
            "different target rig",
        ),
        (
            RetargetProfile {
                translation: Some(RetargetTranslation {
                    source: "foot_l".to_owned(),
                    target: "hips".to_owned(),
                    scale: 2.0,
                }),
                ..original
            },
            "translation must use a mapped",
        ),
    ] {
        let error = mapping.load_profile(&target, &profile).unwrap_err();
        assert!(format!("{error:#}").contains(diagnostic), "{error:#}");
        assert_eq!(mapping.recipe(&target.joints), initial);
    }
}
