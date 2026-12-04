use std::ops::Range;

use glam::Vec3;
use zeph_rhi::Vertex;

use crate::materials::View;

#[expect(
    clippy::too_many_arguments,
    reason = "Ribbon inputs and shared draw outputs"
)]
pub(super) fn append(
    points: impl Iterator<Item = (Vec3, f32)>,
    width: f32,
    color: [f32; 4],
    camera_facing: bool,
    view: View,
    hdr: bool,
    vertices: &mut Vec<Vertex>,
    mut on_range: impl FnMut(Range<usize>, f32),
) {
    if width <= 0.0 || color[3] <= 0.0 {
        return;
    }
    let mut last = None;
    let mut points = points
        .filter(|&(position, _)| {
            if !position.is_finite()
                || last.is_some_and(|last| {
                    travel(last, position, camera_facing).length_squared() <= 1e-12
                })
            {
                return false;
            }
            last = Some(position);
            true
        })
        .peekable();
    let Some((mut start, mut start_fade)) = points.next() else {
        return;
    };
    let mut previous_end = None;
    let mut next_side = None;
    let half_width = width * 0.5;
    let side_of = |start, end| side(start, end, camera_facing, view);
    while let Some((end, end_fade)) = points.next() {
        let side = next_side.unwrap_or_else(|| side_of(start, end));
        next_side = points.peek().map(|&(next, _)| side_of(end, next));
        let start_edge = previous_end.unwrap_or(side * half_width);
        let end_edge = next_side.map_or(side, |next| join(side, next)) * half_width;
        if start_fade > 0.0 || end_fade > 0.0 {
            let first = vertices.len();
            let corners = [
                (start - start_edge, start_fade),
                (end - end_edge, end_fade),
                (end + end_edge, end_fade),
                (start + start_edge, start_fade),
            ];
            for index in [0, 1, 2, 0, 2, 3] {
                let (position, fade) = corners[index];
                let mut color = color;
                color[3] *= fade.clamp(0.0, 1.0);
                vertices.push(Vertex {
                    clip_position: (view.clip * position.extend(1.0)).to_array(),
                    color,
                    uv: [0.5; 2],
                    normal_roughness: if hdr {
                        position.extend(0.0).to_array()
                    } else {
                        [0.0; 4]
                    },
                    ..Vertex::default()
                });
            }
            let center = start * 0.5 + end * 0.5;
            let depth = if hdr {
                view.view_depth.dot(center.extend(1.0))
            } else {
                view.blend_depth(center)
            };
            on_range(first..vertices.len(), depth);
        }
        previous_end = Some(end_edge);
        start = end;
        start_fade = end_fade;
    }
}

fn travel(start: Vec3, end: Vec3, camera_facing: bool) -> Vec3 {
    let delta = end - start;
    if camera_facing {
        delta
    } else {
        delta.truncate().extend(0.0)
    }
}

fn side(start: Vec3, end: Vec3, camera_facing: bool, view: View) -> Vec3 {
    let tangent = travel(start, end, camera_facing).normalize();
    if !camera_facing {
        return Vec3::Z.cross(tangent);
    }
    let to_eye = if view.orthographic {
        -view.view_depth.truncate()
    } else {
        view.eye - (start * 0.5 + end * 0.5)
    };
    let side = to_eye.normalize_or_zero().cross(tangent);
    if side.length_squared() > 1e-8 {
        return side.normalize();
    }
    let right = view.clip.row(0).truncate();
    (right - tangent * right.dot(tangent))
        .try_normalize()
        .unwrap_or_else(|| tangent.any_orthonormal_vector())
}

fn join(incoming: Vec3, outgoing: Vec3) -> Vec3 {
    let miter = (incoming + outgoing).normalize_or_zero();
    let alignment = miter.dot(incoming);
    // Pinch through a reversal. Cap the remaining miters at twice the half width.
    if alignment < 0.25 {
        Vec3::ZERO
    } else {
        miter / alignment.max(0.5)
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec4};

    use crate::ViewStyle;

    use super::*;

    fn view() -> View {
        View {
            clip: Mat4::IDENTITY,
            eye: Vec3::Z,
            view_depth: -Vec4::Z,
            level_back: Vec3::Z,
            style: ViewStyle::Standard,
            orthographic: true,
        }
    }

    #[test]
    fn planar_segments_share_the_corner_and_fade_by_sample_age() {
        let mut vertices = vec![Vertex::default()];
        let mut ranges = Vec::new();
        append(
            [(Vec3::ZERO, 0.0), (Vec3::X, 0.5), (Vec3::X + Vec3::Y, 1.0)].into_iter(),
            0.5,
            [0.3, 0.5, 1.0, 0.8],
            false,
            view(),
            false,
            &mut vertices,
            |range, depth| ranges.push((range, depth)),
        );
        assert_eq!(ranges, [(1..7, 0.0), (7..13, 0.0)]);
        let (first, second) = vertices[1..].split_at(6);
        assert_eq!(first[0].clip_position, [0.0, -0.25, 0.0, 1.0]);
        assert_eq!(first[1].clip_position, second[0].clip_position);
        assert_eq!(first[2].clip_position, second[5].clip_position);
        assert_eq!(first[0].color, [0.3, 0.5, 1.0, 0.0]);
        assert_eq!(first[2].color[3], 0.4);
        assert_eq!(second[2].color[3], 0.8);
        assert!(vertices[1..].iter().all(|vertex| vertex.uv == [0.5; 2]));
    }

    #[test]
    fn coincident_points_and_reversal_produce_bounded_shared_edges() {
        let mut vertices = Vec::new();
        append(
            [
                (Vec3::ZERO, 1.0),
                (Vec3::X, 1.0),
                (Vec3::X, 1.0),
                (Vec3::ZERO, 1.0),
            ]
            .into_iter(),
            0.5,
            [1.0; 4],
            false,
            view(),
            false,
            &mut vertices,
            |_, _| (),
        );
        assert_eq!(vertices.len(), 12);
        for index in [1, 2, 6, 11] {
            assert_eq!(vertices[index].clip_position, [1.0, 0.0, 0.0, 1.0]);
        }
        assert!(
            vertices
                .iter()
                .all(|vertex| vertex.clip_position[1].abs() <= 0.25)
        );
    }

    #[test]
    fn camera_aligned_hdr_segments_keep_world_corners_across_near_clip() {
        let view = View {
            clip: Mat4::perspective_infinite_reverse_rh(1.0, 1.0, 0.1),
            eye: Vec3::ZERO,
            orthographic: false,
            ..view()
        };
        let mut vertices = Vec::new();
        let mut ranges = Vec::new();
        append(
            [(Vec3::Z * -0.01, 1.0), (Vec3::NEG_Z, 1.0)].into_iter(),
            0.5,
            [1.0; 4],
            true,
            view,
            true,
            &mut vertices,
            |range, depth| ranges.push((range, depth)),
        );
        assert_eq!(ranges, [(0..6, 0.505)]);
        assert!(vertices[0].clip_position[2] > vertices[0].clip_position[3]);
        assert!(vertices[1].clip_position[2] < vertices[1].clip_position[3]);
        for vertex in vertices {
            let world = Vec3::from_array(vertex.normal_roughness[..3].try_into().unwrap());
            assert!((world.x.abs() - 0.25).abs() < 1e-6);
            assert_eq!(
                vertex.clip_position,
                (view.clip * world.extend(1.0)).to_array()
            );
        }
    }
}
