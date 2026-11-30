use std::ops::Range;

use crate::radiance_geometry::RadianceVertex;

use super::*;

fn triangle(x: f32) -> RadianceTriangle {
    RadianceTriangle {
        vertices: [[x, 0.0, 0.0], [x + 0.5, 0.0, 0.0], [x, 1.0, 0.0]].map(|position| {
            RadianceVertex {
                position,
                normal: [0.0, 0.0, 1.0],
                color: [1.0; 4],
                emissive: [1.0, position[1] * 2.0, 3.0],
                uv: [0.0; 2],
            }
        }),
        material: None,
        alpha: AlphaMode::Opaque,
        double_sided: true,
    }
}

fn receiver_vertex(position: [f32; 3], normal: [f32; 3]) -> LightingVertex {
    LightingVertex {
        position,
        normal,
        ..LightingVertex::default()
    }
}

#[test]
fn authored_words_keep_the_runtime_layout_and_original_id() {
    let valid = triangle(2.0);
    let root = [2.0, 0.0, 0.0, 2.5, 1.0, 0.0].map(f32::to_bits);
    let positions = [2.0, 0.0, 0.0, 2.5, 0.0, 0.0, 2.0, 1.0, 0.0].map(f32::to_bits);
    let emissions = [1.0, 0.0, 3.0, 1.0, 0.0, 3.0, 1.0, 2.0, 3.0].map(f32::to_bits);
    let degenerate = RadianceTriangle {
        vertices: [valid.vertices[0]; 3],
        ..valid
    };
    assert_eq!(pack(&[]).unwrap(), [0, 0, 0, 8, 8, 8, 0, 0]);
    assert_eq!(pack(&[degenerate]).unwrap(), pack(&[]).unwrap());
    let words = pack(&[degenerate, valid]).unwrap();
    assert_eq!(words[0..8], [1, 1, 0, 8, 16, 36, 0, 0]);
    assert_eq!(words[8..14], root);
    assert_eq!(words[14..16], [LEAF, 1]);
    assert_eq!(words[16..25], positions);
    assert_eq!(words[25..34], emissions);
    assert_eq!(words[34..], [1, 1]);
}

fn check_node(words: &[u32], nodes: &mut [bool], node: usize) -> (Range<usize>, usize) {
    assert!(!std::mem::replace(&mut nodes[node], true));
    let node_offset = words[3] as usize + node * 8;
    let first = words[node_offset + 6];
    let second = words[node_offset + 7] as usize;
    let (range, escape) = if first & LEAF != 0 {
        let start = (first & !LEAF) as usize;
        assert!((1..=4).contains(&second));
        (start..start + second, node + 1)
    } else {
        let first = first as usize;
        assert_eq!(first, node + 1);
        assert!(first < second && second <= nodes.len());
        let (left, right_node) = check_node(words, nodes, first);
        let (right, end) = check_node(words, nodes, right_node);
        assert_eq!(second, end);
        assert_eq!(left.end, right.start);
        (left.start..right.end, end)
    };
    for axis in 0..3 {
        let coords = range.clone().flat_map(|triangle| {
            let offset = words[4] as usize + triangle * 20;
            [0, 3, 6].map(|vertex| f32::from_bits(words[offset + vertex + axis]))
        });
        let [lo, hi] = coords.fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], value| {
            [lo.min(value), hi.max(value)]
        });
        assert_eq!(f32::from_bits(words[node_offset + axis]), lo);
        assert_eq!(f32::from_bits(words[node_offset + 3 + axis]), hi);
    }
    (range, escape)
}

#[test]
fn median_bvh_is_deterministic_and_covers_all_triangles_once() {
    let triangles = (0..1031)
        .map(|index| triangle(((index * 197) % 11) as f32))
        .collect::<Vec<_>>();
    let words = pack(&triangles).unwrap();
    assert_eq!(words, pack(&triangles).unwrap());
    assert_eq!(words.len(), words[5] as usize);
    let mut nodes = vec![false; words[0] as usize];
    let count = nodes.len();
    assert_eq!(
        check_node(&words, &mut nodes, 0),
        (0..triangles.len(), count)
    );
    assert!(nodes.into_iter().all(|visited| visited));
    let mut ids = words[words[4] as usize..]
        .as_chunks::<20>()
        .0
        .iter()
        .map(|record| record[19] as usize)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, (0..triangles.len()).collect::<Vec<_>>());
}

#[test]
fn receiver_mapping_preserves_normals_and_reuses_exact_vertices() {
    let origin = receiver_vertex([0.0; 3], [0.0, 0.0, 1.0]);
    let signed_zero = receiver_vertex([-0.0; 3], [-0.0, 0.0, 2.0]);
    let tilted = receiver_vertex([0.0; 3], [0.02, 0.0, 1.0]);
    let opposite = receiver_vertex([0.0; 3], [0.0, 0.0, -1.0]);
    let moved = receiver_vertex([f32::EPSILON, 0.0, 0.0], origin.normal);
    let large = receiver_vertex([32_768.0, 2.0, 0.0], [-1.0, 0.0, -0.0]);
    let vertices = [origin, signed_zero, tilted, opposite, moved, large];
    let (receivers, map) = receivers(&vertices, Triangles::Flat(&[]), None).unwrap();

    assert_eq!(map, [0, 0, 1, 2, 3, 4]);
    assert_eq!(
        receivers[0].normal.map(f32::to_bits),
        origin.normal.map(f32::to_bits)
    );
    assert_eq!(receivers[0].position, [0.0, 0.0, NORMAL_OFFSET]);
    assert_eq!(receivers[1].orientation, receivers[0].orientation);
    assert!(receivers[1].normal[0] > 0.019);
    assert_ne!(receivers[2].orientation, receivers[0].orientation);
    assert_eq!(receivers[2].position, [0.0, 0.0, -NORMAL_OFFSET]);
    assert_eq!(receivers[3].position[0], f32::EPSILON);
    assert_eq!(receivers[4].position[0], 32_768.0_f32.next_down());
}

#[test]
fn rejects_invalid_receiver_geometry_and_word_ranges() {
    assert!(header(u32::MAX, 1).is_err());
    assert!(header(1, u32::MAX).is_err());
    let mut invalid = triangle(0.0);
    invalid.vertices[0].position[0] = f32::NAN;
    assert!(pack(&[invalid]).is_err());
    invalid = triangle(0.0);
    invalid.vertices[1].emissive[1] = f32::INFINITY;
    assert!(pack(&[invalid]).is_err());
    invalid = triangle(0.0);
    invalid.alpha = AlphaMode::Mask;
    assert!(pack(&[invalid]).is_err());

    let valid = receiver_vertex([0.0; 3], [0.0, 0.0, 1.0]);
    assert!(receivers(&[valid; 2], Triangles::Flat(&[]), None).is_err());
    for vertex in [
        receiver_vertex([0.0; 3], [0.0; 3]),
        receiver_vertex([0.0; 3], [0.0, f32::INFINITY, 0.0]),
        receiver_vertex([f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0]),
        receiver_vertex([32_768.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
    ] {
        assert!(receivers(&[valid, vertex, valid], Triangles::Flat(&[]), None).is_err());
    }
}
