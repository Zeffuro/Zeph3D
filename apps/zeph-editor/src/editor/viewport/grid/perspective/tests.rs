use std::time::Duration;

use zeph_render::{CameraPose, EditorProjection, SceneRenderer};

use super::{super::tests::blank_project, *};
use crate::editor::viewport::SnapSettings;

fn camera() -> EditorCamera {
    EditorCamera::from_pose(CameraPose {
        target: [0.0, 0.39, 0.0],
        yaw: 0.68,
        pitch: -0.12,
        roll: 0.0,
        distance: 1.57,
        projection: EditorProjection::Perspective,
        orthographic_depth: 0.0,
        fov_y_degrees: Some(40.0),
        orthographic_height: None,
    })
    .unwrap()
}

fn projection(camera: EditorCamera) -> anyhow::Result<ViewportProjection> {
    let project = blank_project()?;
    let mut scene = SceneRenderer::authored(&project, 0)?;
    scene.capture_viewport_projection(true);
    scene.frame_at_current_pose_with_camera(
        &project,
        crate::preview::SIZE,
        Duration::ZERO,
        &camera,
    )?;
    Ok(scene.captured_viewport_projection().unwrap())
}

#[test]
fn shallow_perspective_grid_contains_both_families_beyond_the_old_patch() -> anyhow::Result<()> {
    let camera = camera();
    let view = projection(camera)?;
    let scale = GridScale::new(view, camera, SnapSettings::default()).unwrap();
    assert_eq!(scale.label(false), "1 m");
    let clip = Mat4::from_cols_array_2d(&view.clip_from_world()).as_dmat4();
    let world = DVec4::new(-4.0, 0.0, -6.0, 1.0);
    assert!(-world.x > scale.span + scale.spacing);
    let p = clip * world;
    let crossing = p.truncate().truncate() / p.w;
    assert!(crossing.abs().max_element() < 0.95);
    let mut directions = Vec::new();
    for_lines(view, camera, scale, |line| {
        let [a, b] = line.segment.map(|p| p.truncate().truncate() / p.w);
        let direction = (b - a).normalize();
        if (crossing - a).perp_dot(direction).abs() < 1e-8 && (crossing - a).dot(crossing - b) < 0.0
        {
            directions.push(direction);
        }
    });
    assert_eq!(directions.len(), 2);
    assert!(directions[0].perp_dot(directions[1]).abs() > 0.05);
    Ok(())
}

#[test]
fn perspective_grid_keeps_a_bounded_mesh_and_fades_its_depth_cutoff() -> anyhow::Result<()> {
    let camera = camera();
    let view = projection(camera)?;
    let extent = view.extent();
    let rect = Rect::from_min_max(Pos2::ZERO, pos2(extent.width as f32, extent.height as f32));
    for translation in [0.25, f32::MIN_POSITIVE, f32::MAX] {
        let scale = GridScale::new(
            view,
            camera,
            SnapSettings {
                enabled: true,
                translation,
                ..SnapSettings::default()
            },
        )
        .unwrap();
        let mut bounded_lines = 0;
        let mut fading_lines = 0;
        for_lines(view, camera, scale, |line| {
            bounded_lines += 1;
            let far = line.segment.map(|p| p.w).into_iter().fold(0.0, f64::max);
            assert!(far <= line.max_depth * (1.0 + 1e-10));
            let at_cutoff = (far / line.max_depth - 1.0).abs() < 1e-10;
            let starts_at_cutoff = line.segment[0].w > line.segment[1].w;
            let mut ribbon = Mesh::default();
            line.paint(
                DVec2::new(f64::from(rect.width()), -f64::from(rect.height())) * 0.5,
                rect.center(),
                &mut ribbon,
                &mut GridMask::default(),
            );
            if at_cutoff && !ribbon.is_empty() {
                fading_lines += 1;
                let index = if starts_at_cutoff {
                    1
                } else {
                    ribbon.vertices.len() - 2
                };
                assert_eq!(ribbon.vertices[index].color, Color32::TRANSPARENT);
            }
        });
        assert!((2..=98).contains(&bounded_lines));
        if translation == 0.25 {
            assert!(fading_lines > 0);
        }
        let mesh = mesh(view, camera, scale, rect, &mut GridMask::default());
        assert!(mesh.is_valid() && !mesh.is_empty());
        assert!(
            mesh.vertices
                .iter()
                .all(|v| rect.expand(1.02).contains(v.pos))
        );
    }
    Ok(())
}

#[test]
fn perspective_grid_follows_the_visible_plane_after_flying_away() -> anyhow::Result<()> {
    let mut camera = EditorCamera::from_pose(CameraPose {
        pitch: -0.65,
        fov_y_degrees: Some(5.0),
        ..camera().pose()
    })?;
    camera.fly([0.0; 2], [0.0, 512.0, 0.0])?;
    let view = projection(camera)?;
    let scale = GridScale::new(view, camera, SnapSettings::default()).unwrap();
    assert!(scale.spacing >= 4.0);
    let viewport = DVec2::new(480.0, -300.0);
    let mut directions = Vec::new();
    for_lines(view, camera, scale, |line| {
        let [a, b] = line.segment.map(|p| p.truncate().truncate() / p.w);
        let mut ribbon = Mesh::default();
        line.paint(viewport, Pos2::ZERO, &mut ribbon, &mut GridMask::default());
        if !ribbon.is_empty() {
            directions.push((b - a).normalize());
        }
    });
    assert!((4..=98).contains(&directions.len()));
    assert!(
        directions
            .iter()
            .any(|d| d.perp_dot(directions[0]).abs() > 0.1)
    );
    Ok(())
}

#[test]
fn perspective_mesh_leaves_a_gap_across_the_whole_hud_without_joining_its_edges()
-> anyhow::Result<()> {
    let camera = camera();
    let view = projection(camera)?;
    let scale = GridScale::new(view, camera, SnapSettings::default()).unwrap();
    let rect = Rect::from_min_max(pos2(20.0, 20.0), pos2(980.0, 620.0));
    let hud = Rect::from_min_max(pos2(450.0, 20.0), pos2(550.0, 620.0));
    let mut mask = GridMask::new(std::iter::once(hud));
    let cut = mesh(view, camera, scale, rect, &mut mask);
    assert!(!cut.is_empty() && cut.is_valid());
    assert!(cut.vertices.iter().any(|v| v.pos.x < hud.left()));
    assert!(cut.vertices.iter().any(|v| v.pos.x > hud.right()));
    for tri in cut.indices.as_chunks::<3>().0 {
        let xs = || tri.iter().map(|&idx| cut.vertices[idx as usize].pos.x);
        assert!(xs().all(|x| x < hud.left()) || xs().all(|x| x > hud.right()));
    }
    let mut full = GridMask::new(std::iter::once(rect));
    assert!(mesh(view, camera, scale, rect, &mut full).is_empty());
    Ok(())
}

#[test]
fn clipping_preserves_the_original_grid_fade_between_stops() {
    let clear = Color32::TRANSPARENT;
    let white = Color32::WHITE;
    let stops = [(0.0, clear), (0.5, white), (0.5, white), (1.0, clear)];
    let half = clear.lerp_to_gamma(white, 0.5);
    assert_eq!(
        clipped_stops(&stops, [0.25, 0.75]).collect::<Vec<_>>(),
        [(0.25, half), (0.5, white), (0.5, white), (0.75, half)]
    );
}
