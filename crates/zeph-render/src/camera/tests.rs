use std::{path::Path, time::Duration};

use super::*;
use crate::{SceneRenderer, ViewportProjection};

const SIZE: Extent = Extent {
    width: 960,
    height: 600,
};

#[test]
fn frame_terrain_fits_offset_terrain_from_an_edge_on_view() -> Result<()> {
    let project = Project::read_manifest(
        br#"{"version":1,"title":"Terrain","default_scene":"main","scenes":[{"id":"main","title":"Main",
             "background":[0,0,0],"geometry":{"type":"entities","entities":[]}}]}"#
            .as_slice(),
    )?;
    let mut terrain = crate::TerrainSettings {
        origin: [26.0, 5.0, -17.0],
        ..Default::default()
    };
    terrain.heights[0] = -1.0;
    terrain.heights[1] = 3.0;
    let extent = Extent {
        width: 540,
        height: 820,
    };
    for projection in [
        EditorProjection::Perspective,
        EditorProjection::Orthographic,
    ] {
        let mut camera = EditorCamera::for_scene(&project.scenes[0]);
        camera.set_projection(projection)?;
        camera.frame_terrain(&terrain, extent)?;
        assert_eq!(camera.projection(), projection);
        assert_eq!(camera.target(), [30.0, 6.0, -13.0]);
        assert!(camera.eye()[1] > 6.0);
        let projected =
            ViewportProjection::new(extent, camera.view(extent, ViewStyle::Standard).clip);
        let (min, max) = terrain.bounds();
        for corner in corners(min.as_dvec3(), max.as_dvec3()) {
            let [x, y] = projected
                .project(corner.as_vec3().to_array())
                .context("terrain corner should be visible")?;
            assert!(x > 0.0 && x < f64::from(extent.width));
            assert!(y > 0.0 && y < f64::from(extent.height));
        }
    }
    Ok(())
}

#[test]
fn finite_perspective_far_preserves_the_lens_and_clips_at_the_requested_distance() -> Result<()> {
    let camera = EditorCamera::from_pose(CameraPose {
        target: [0.0; 3],
        yaw: 0.0,
        pitch: 0.0,
        roll: 0.0,
        distance: 4.0,
        projection: EditorProjection::Perspective,
        orthographic_depth: 0.0,
        fov_y_degrees: Some(55.0),
        orthographic_height: None,
    })?;
    let far = 50.0;
    let view = camera
        .with_perspective_far(far)?
        .view(SIZE, ViewStyle::Standard);
    let depth = |z: f32| {
        let clip = view.clip * (view.eye + Vec3::NEG_Z * z).extend(1.0);
        clip.z / clip.w
    };
    assert!((depth(NEAR) - 1.0).abs() < 1e-5);
    assert!(depth(far).abs() < 1e-6);
    assert!(depth(far + 1.0) < 0.0);
    let prior = camera.view(SIZE, ViewStyle::Standard).clip;
    for row in [0, 1, 3] {
        assert_eq!(view.clip.row(row), prior.row(row));
    }
    assert!(camera.with_perspective_far(NEAR).is_err());
    Ok(())
}

#[test]
fn navigation_moves_the_camera_about_the_expected_anchor() -> Result<()> {
    let project = Project::read_manifest(
        include_bytes!("../../../../projects/showcase/project.json").as_slice(),
    )?;
    let mut camera = EditorCamera::for_scene(&project.scenes[project.scene_index(Some("cube"))?]);
    let initial = camera;
    let origin = [0.0; 3];
    camera.pan([70.0, -28.0], SIZE)?;
    let projected =
        ViewportProjection::new(SIZE, camera.view(SIZE, ViewStyle::Standard).clip).project(origin);
    let [x, y] = projected.context("panned origin should be visible")?;
    assert!((x - 550.0).abs() < 0.001 && (y - 272.0).abs() < 0.001);
    camera.pan([-70.0, 28.0], SIZE)?;
    assert_eq!(camera.target(), origin);

    camera.orbit(0.7, -0.5)?;
    assert_eq!(camera.target(), origin);
    assert_ne!(camera.eye(), initial.eye());
    camera.orbit(-0.7, 0.5)?;
    assert!(Vec3::from_array(camera.eye()).abs_diff_eq(Vec3::from_array(initial.eye()), 1e-5));

    let eye = Vec3::from_array(camera.eye());
    camera.fly([0.3, 0.2], [0.0; 3])?;
    assert!(Vec3::from_array(camera.eye()).abs_diff_eq(eye, 1e-5));
    let target = Vec3::from_array(camera.target());
    let forward = camera.orientation() * Vec3::NEG_Z;
    camera.fly([0.0; 2], [0.0, 0.0, 2.0])?;
    assert!(Vec3::from_array(camera.eye()).abs_diff_eq(eye + forward * 2.0, 1e-5));
    assert!(Vec3::from_array(camera.target()).abs_diff_eq(target + forward * 2.0, 1e-5));

    let before_dolly = camera;
    camera.dolly(2.0)?;
    assert!(camera.distance() < before_dolly.distance());
    camera.dolly(-2.0)?;
    assert!((camera.distance() - before_dolly.distance()).abs() < 1e-5);
    let before_switch = camera;
    let target = camera.target();
    let clip = camera.view(SIZE, ViewStyle::Standard).clip;
    let project_target = ViewportProjection::new(SIZE, clip)
        .project(target)
        .context("perspective target")?;
    camera.set_projection(EditorProjection::Orthographic)?;
    let ortho = camera.view(SIZE, ViewStyle::Standard).clip;
    let ortho_target = ViewportProjection::new(SIZE, ortho)
        .project(target)
        .context("orthographic target")?;
    assert!((project_target[0] - ortho_target[0]).abs() < 1e-4);
    assert!((project_target[1] - ortho_target[1]).abs() < 1e-4);
    camera.set_projection(EditorProjection::Perspective)?;
    assert_eq!(camera, before_switch);
    assert_eq!(clip, camera.view(SIZE, ViewStyle::Standard).clip);
    Ok(())
}

#[test]
fn axis_views_keep_orthographic_alignment_and_pixel_pan() -> Result<()> {
    let project = Project::read_manifest(
        include_bytes!("../../../../projects/showcase/project.json").as_slice(),
    )?;
    let mut camera = EditorCamera::for_scene(&project.scenes[project.scene_index(Some("cube"))?]);
    camera.pan([81.0, -22.0], SIZE)?;
    let target = Vec3::from_array(camera.target());
    let distance = camera.distance();
    use EditorAxisView::*;
    for (view, back, up) in [
        (Front, Vec3::Z, Vec3::Y),
        (Back, Vec3::NEG_Z, Vec3::Y),
        (Left, Vec3::NEG_X, Vec3::Y),
        (Right, Vec3::X, Vec3::Y),
        (Top, Vec3::Y, Vec3::NEG_Z),
        (Bottom, Vec3::NEG_Y, Vec3::Z),
    ] {
        camera.set_axis_view(view);
        assert_eq!(camera.axis_view(), Some(view));
        assert_eq!(camera.target(), target.to_array());
        assert_eq!(camera.distance(), distance);
        assert!(
            (Vec3::from_array(camera.eye()) - target)
                .normalize()
                .abs_diff_eq(back, 1e-6)
        );
        let project = |camera: EditorCamera, point: Vec3| {
            ViewportProjection::new(SIZE, camera.view(SIZE, ViewStyle::Standard).clip)
                .project(point.to_array())
                .map(glam::DVec2::from_array)
                .context("point should be visible in axis view")
        };
        let center = project(camera, target)?;
        assert!(center.abs_diff_eq(glam::DVec2::new(480.0, 300.0), 0.001));
        assert!(center.abs_diff_eq(project(camera, target + back)?, 0.001));
        let above = project(camera, target + up)?;
        assert!((above.x - center.x).abs() < 0.001 && above.y < center.y);
        assert!(project(camera, target + up.cross(back))?.x > center.x);
        let mut moved = camera;
        moved.pan([37.0, -19.0], SIZE)?;
        assert!(project(moved, target)?.abs_diff_eq(center + glam::DVec2::new(37.0, -19.0), 0.001));
        moved.fly([0.0; 2], [1.0, 0.0, 0.0])?;
        assert_eq!(moved.axis_view(), Some(view));
    }
    camera.orbit(0.0, -0.5)?;
    assert_eq!(camera.axis_view(), None);
    assert_eq!(camera.projection(), EditorProjection::Orthographic);
    Ok(())
}

#[test]
fn groups_frame_their_drawn_descendants_without_changing_authored_or_player_state() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("entity-workshop"))?;
    let initial = EditorCamera::for_scene(&project.scenes[index]);
    let mut camera = initial;
    let manifest = serde_json::to_vec(&project)?;
    let mut player = SceneRenderer::new(&project, index)?;
    let mut preview = SceneRenderer::new(&project, index)?;
    let player_vertices =
        clip_positions(player.frame_at_current_pose(&project, SIZE, Duration::ZERO)?);
    assert_eq!(
        player_vertices,
        clip_positions(preview.frame_at_current_pose_with_camera(
            &project,
            SIZE,
            Duration::ZERO,
            &initial
        )?)
    );
    for (index, scene) in project.scenes.iter().enumerate() {
        let player_view = if let Some(view) = scene.play_camera_view() {
            SceneRenderer::new(&project, index)?
                .sampled_camera(scene, view)?
                .view(SIZE, scene.style)
        } else {
            Camera::for_scene(scene).projection(SIZE, scene.style)
        };
        let editor = EditorCamera::for_scene(scene);
        let current = editor.view(SIZE, scene.style);
        assert_eq!(current.clip, player_view.clip, "{}", scene.id);
        assert_eq!(current.eye, player_view.eye, "{}", scene.id);
    }

    camera.frame_selection(&project, index, &["assembly".into()], SIZE)?;
    let mut descendants = initial;
    descendants.frame_selection(
        &project,
        index,
        &["beacon".into(), "left-marker".into()],
        SIZE,
    )?;
    assert_eq!(camera, descendants);
    assert_ne!(camera.target(), initial.target());
    let updated = clip_positions(preview.frame_at_current_pose_with_camera(
        &project,
        SIZE,
        Duration::ZERO,
        &camera,
    )?);
    assert_ne!(player_vertices, updated);
    let pick = preview
        .authored_pick_frame(SIZE)
        .context("preview pick frame")?;
    let beacon = project.scenes[index]
        .entities()
        .context("missing entities")?
        .world_transforms("beacon")?
        .context("missing beacon")?;
    let beacon_pixel = pick
        .view()
        .project(beacon.world.w_axis.truncate().to_array())
        .context("focused beacon should be visible")?;
    assert_eq!(pick.pick(beacon_pixel), Some("beacon"));
    assert_eq!(
        player_vertices,
        clip_positions(preview.frame_at_current_pose(&project, SIZE, Duration::ZERO)?)
    );

    let inverse = initial.view(SIZE, ViewStyle::Standard).clip.inverse();
    let (min, max) = player_vertices
        .iter()
        .map(|&position| {
            let world = inverse * Vec4::from_array(position);
            world.truncate() / world.w
        })
        .fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(min, max), world| (min.min(world), max.max(world)),
        );
    camera.frame_selection(
        &project,
        index,
        &["assembly".into(), "right-marker".into()],
        SIZE,
    )?;
    assert!(Vec3::from_array(camera.target()).abs_diff_eq((min + max) * 0.5, 1e-5));
    assert_eq!(serde_json::to_vec(&project)?, manifest);
    Ok(())
}

#[test]
fn framing_keeps_extreme_authored_bounds_in_both_projections() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
        "version":1,"title":"Bounds","default_scene":"large","scenes":[
            {"id":"large","title":"Large","background":[0,0,0],
             "geometry":{"type":"entities","entities":[
                {"id":"root","name":"Root","transform":{
                    "translation":[210000,20000,-97000],"rotation_degrees":[0,22,10]}},
                {"id":"tall","name":"Tall","parent":"root","transform":{
                    "translation":[-70000,-120000,3000],"scale":[200000,480000,8500]},
                 "visual":{"type":"cube"}},
                {"id":"wide","name":"Wide","parent":"root","transform":{
                    "translation":[170000,120000,-34000],"scale":[220000,27000,760000]},
                 "visual":{"type":"cube"}}]}},
            {"id":"tiny","title":"Tiny","background":[0,0,0],
             "geometry":{"type":"entities","entities":[
                {"id":"root","name":"Root","transform":{
                    "translation":[890000,-800,400000],"scale":[0.000002,0.000002,0.000002]},
                 "visual":{"type":"cube"}}]}}
        ]
    }"#
        .as_slice(),
    )?;
    for index in 0..project.scenes.len() {
        let mut renderer = SceneRenderer::new(&project, index)?;
        for extent in [
            Extent {
                width: 1,
                height: u32::MAX,
            },
            Extent {
                width: u32::MAX,
                height: 1,
            },
            SIZE,
        ] {
            let mut camera = EditorCamera::for_scene(&project.scenes[index]);
            camera.orbit(0.73, 0.27)?;
            camera.frame_selection(&project, index, &["root".into()], extent)?;
            for projection in [
                EditorProjection::Perspective,
                EditorProjection::Orthographic,
            ] {
                camera.set_projection(projection)?;
                let frame = renderer.frame_at_current_pose_with_camera(
                    &project,
                    extent,
                    Duration::ZERO,
                    &camera,
                )?;
                assert!(frame.vertex_count() >= 36);
                for [x, y, z, w] in clip_positions(frame) {
                    assert!(
                        x.abs() < w && y.abs() < w && (0.0..w).contains(&z),
                        "{index} {projection:?} {extent:?}: {:?}",
                        [x, y, z, w],
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn rejected_navigation_preserves_the_previous_view() -> Result<()> {
    let project = Project::read_manifest(
        include_bytes!("../../../../projects/showcase/project.json").as_slice(),
    )?;
    let index = project.scene_index(Some("entity-workshop"))?;
    let before = EditorCamera::for_scene(&project.scenes[index]);
    let mut camera = before;
    assert!(camera.orbit(0.2, f32::NAN).is_err());
    assert!(camera.pan([f32::INFINITY, 0.0], SIZE).is_err());
    assert!(camera.pan([1.0, 1.0], Extent::default()).is_err());
    assert!(camera.fly([0.6, 0.7], [f32::MAX, 0.0, 0.0]).is_err());
    assert!(camera.dolly(f32::NAN).is_err());
    assert!(
        camera
            .frame_selection(&project, index, &["stale".into()], SIZE)
            .is_err()
    );
    assert!(
        camera
            .frame_selection(&project, index, &["beacon".into()], SIZE)
            .is_err()
    );
    assert_eq!(camera, before);
    Ok(())
}

fn clip_positions(frame: crate::SceneFrame<'_>) -> Vec<[f32; 4]> {
    frame
        .vertices
        .iter()
        .map(|vertex| vertex.clip_position)
        .collect()
}
