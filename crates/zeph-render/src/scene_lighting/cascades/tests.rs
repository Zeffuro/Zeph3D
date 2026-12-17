use super::*;
use crate::ViewStyle;
use zeph_rhi::LightingVertex;

fn camera(eye: Vec3, forward: Vec3, orthographic: bool, aspect: f32) -> View {
    let view = Mat4::look_to_rh(eye, forward, Vec3::Y);
    let projection = if orthographic {
        Mat4::orthographic_rh(-3.0 * aspect, 3.0 * aspect, -3.0, 3.0, 100.0, 0.1)
    } else {
        Mat4::perspective_infinite_reverse_rh(0.8, aspect, 0.1)
    };
    View {
        clip: projection * view,
        eye,
        view_depth: -view.row(2),
        level_back: Vec3::Z,
        style: ViewStyle::Standard,
        orthographic,
    }
}

fn test_cascades() -> (ShadowCascades, [LightingVertex; 2], Vec3) {
    let vertices = [[-3.0, -1.0, -17.0], [4.0, 4.0, 3.0]].map(|position| LightingVertex {
        position,
        ..Default::default()
    });
    (
        ShadowCascades::new(
            ShadowCascadeSettings::default(),
            vertices.map(|vertex| Vec3::from_array(vertex.position)),
        ),
        vertices,
        Vec3::new(0.2, 0.8, 0.5).normalize(),
    )
}

#[test]
fn each_map_fits_its_frustum_slice_and_keeps_offscreen_caster_depth() {
    let (cascades, vertices, sun) = test_cascades();
    for orthographic in [false, true] {
        for aspect in [0.5, 1.6, 3.0] {
            let eye = Vec3::new(3.0, 4.0, 7.0);
            let view = camera(eye, -eye.normalize(), orthographic, aspect);
            let rays = ViewRays::from_view(view).unwrap();
            let (near, data) = cascades.matrices(view, sun).unwrap();
            let far = Mat4::from_cols_array_2d(&data.far_matrix);
            let [start, end, fade, max] = data.depth;
            assert!(start < end && end < fade && fade < max);
            for (matrix, corners) in [
                (near, rays.slice(rays.near, end)),
                (far, rays.slice(start, max)),
            ] {
                for corner in corners {
                    let clip = matrix.transform_point3(corner);
                    assert!(clip.x.abs() < 1.0 && clip.y.abs() < 1.0, "{clip:?}");
                }
                for vertex in vertices {
                    let depth = matrix.transform_point3(Vec3::from_array(vertex.position)).z;
                    assert!((0.0..1.0).contains(&depth), "{depth}");
                }
            }
        }
    }
}

#[test]
fn small_camera_pan_changes_the_projection_only_in_whole_shadow_texels() {
    let (cascades, _, sun) = test_cascades();
    let eye = Vec3::new(3.0, 4.0, 7.0);
    let forward = -eye.normalize();
    let first = cascades
        .matrices(camera(eye, forward, false, 1.6), sun)
        .unwrap();
    let second = cascades
        .matrices(camera(eye + Vec3::X * 0.006, forward, false, 1.6), sun)
        .unwrap();
    for (before, after) in [
        (first.0, second.0),
        (
            Mat4::from_cols_array_2d(&first.1.far_matrix),
            Mat4::from_cols_array_2d(&second.1.far_matrix),
        ),
    ] {
        assert_eq!(before.x_axis, after.x_axis);
        assert_eq!(before.y_axis, after.y_axis);
        let delta = (after.w_axis - before.w_axis) * (cascade_tile_size() as f32 * 0.5);
        for steps in [delta.x, delta.y] {
            assert!(
                steps.abs() <= 1.001 && (steps.round() - steps).abs() < 0.001,
                "{steps}"
            );
        }
    }
}

#[test]
fn existing_scenes_keep_box_filter_and_new_cascades_use_tent() {
    let legacy: ShadowCascadeSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(legacy.filter, ShadowFilter::Box);
    assert!(
        serde_json::to_value(legacy)
            .unwrap()
            .get("filter")
            .is_none()
    );
    assert_eq!(ShadowCascadeSettings::default().filter, ShadowFilter::Tent);
    let (mut cascades, _, sun) = test_cascades();
    let eye = Vec3::new(3.0, 4.0, 7.0);
    for (name, code) in [("box", 0.0), ("tent", 1.0), ("bilinear", 2.0)] {
        let settings: ShadowCascadeSettings =
            serde_json::from_value(serde_json::json!({ "filter": name })).unwrap();
        cascades.filter = settings.filter;
        let (_, data) = cascades
            .matrices(camera(eye, -eye.normalize(), false, 1.6), sun)
            .unwrap();
        assert_eq!(data.bias[2..], [code, 0.0]);
        let encoded = serde_json::to_value(settings).unwrap();
        assert_eq!(
            serde_json::from_value::<ShadowCascadeSettings>(encoded).unwrap(),
            settings
        );
    }
    assert!(serde_json::from_str::<ShadowCascadeSettings>(r#"{"filter":"unknown"}"#).is_err());
}
