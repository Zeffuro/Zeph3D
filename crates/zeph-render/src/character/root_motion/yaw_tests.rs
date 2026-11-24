use std::path::Path;

use glam::Quat;
use zeph_asset::JointKeyframe;

use super::*;

fn turn() -> Result<(Project, RootMotionSettings)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&path)?;
    let scene = &project.scenes[project.scene_index(Some("root-turn-workshop"))?];
    let settings = scene
        .character()
        .unwrap()
        .root_motion
        .as_deref()
        .unwrap()
        .clone();
    Ok((project, settings))
}

#[test]
fn root_yaw_crosses_a_loop_without_resetting_heading() -> Result<()> {
    let (project, mut settings) = turn()?;
    settings.looping = true;
    let mut root = RootMotion::load(&project, &settings)?;
    let mut yaw = 0.0;
    for _ in 0..60 {
        let step = root.request(Vec2::NEG_Y, Some(Vec2::NEG_Y));
        root.commit(step);
        yaw += root.snapshot().requested_yaw_degrees.unwrap();
    }
    assert!((yaw - 90.0).abs() < 1e-4);
    assert_eq!(root.snapshot().phase_seconds, 0.0);
    let held_heading = root.request(Vec2::ZERO, None).total_yaw();
    assert!((held_heading.to_degrees() - 90.0).abs() < 1e-4);
    let first = root.request(Vec2::NEG_Y, Some(Vec2::NEG_X));
    root.commit(first);
    assert!((first.total_yaw().to_degrees() - 93.0).abs() < 1e-4);
    assert_eq!(first.displacement(), Vec2::ZERO);
    root.reset();
    assert_eq!(root.request(Vec2::ZERO, None).total_yaw(), 0.0);
    assert_eq!(root.snapshot().requested_yaw_degrees, Some(0.0));
    Ok(())
}

#[test]
fn root_yaw_validates_upright_short_arcs_and_accepts_pure_turns() -> Result<()> {
    let (project, mut settings) = turn()?;
    let source = project.animation_asset(&settings.asset).unwrap();
    settings.clip = 0;
    let make = |rotations: [Quat; 3]| -> Result<SkinAsset> {
        let mut clip = source.clips()[1].clone();
        clip.tracks[0] = [0.0, 0.5, 1.0]
            .into_iter()
            .zip(rotations)
            .map(|(time, rotation)| JointKeyframe {
                time,
                transform: zeph_asset::JointTransform {
                    rotation: rotation.to_array(),
                    ..Default::default()
                },
            })
            .collect();
        SkinAsset::new(
            source.joints().to_vec(),
            vec![clip],
            source.vertices().to_vec(),
            source.indices().to_vec(),
            source.material(),
        )
    };
    let quats =
        [170.0_f32, -170.0, -150.0].map(|degrees| Quat::from_rotation_y(degrees.to_radians()));
    let asset = make([quats[0], -quats[1], quats[2]])?;
    let mut root = RootMotion::new(&asset, &settings)?;
    for _ in 0..60 {
        let step = root.request(Vec2::NEG_Y, None);
        assert_eq!(step.displacement(), Vec2::ZERO);
        root.commit(step);
    }
    assert!((root.request(Vec2::ZERO, None).total_yaw().to_degrees() - 40.0).abs() < 1e-4);
    settings.extract_yaw = false;
    assert!(RootMotion::new(&asset, &settings).is_err());
    settings.extract_yaw = true;
    let tilted = make([Quat::IDENTITY, Quat::from_rotation_x(0.1), Quat::IDENTITY])?;
    assert!(
        RootMotion::new(&tilted, &settings)
            .err()
            .unwrap()
            .to_string()
            .contains("upright")
    );
    let opposite = make([
        Quat::IDENTITY,
        Quat::from_xyzw(0., 1., 0., 0.),
        Quat::IDENTITY,
    ])?;
    assert!(
        RootMotion::new(&opposite, &settings)
            .err()
            .unwrap()
            .to_string()
            .contains("intermediate key")
    );
    settings.speed = 8.0;
    let at_limit = make([
        Quat::IDENTITY,
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_4),
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
    ])?;
    RootMotion::new(&at_limit, &settings)?;
    let fast = make([
        Quat::IDENTITY,
        Quat::from_rotation_y(1.0),
        Quat::from_rotation_y(2.0),
    ])?;
    assert!(
        RootMotion::new(&fast, &settings)
            .err()
            .unwrap()
            .to_string()
            .contains("720 degrees")
    );
    Ok(())
}
