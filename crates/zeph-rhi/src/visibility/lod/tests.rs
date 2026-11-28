use super::super::{ResidentVisibilityInstances, VisibilityMaterialVertex, VisibilityView};
use super::*;

fn quad(indices: Vec<u16>) -> Result<VisibilityMesh> {
    VisibilityMesh::new(
        vec![
            [-0.8, -0.8, 0.0, 1.0],
            [0.8, -0.8, 0.0, 1.0],
            [0.8, 0.8, 0.0, 1.0],
            [-0.8, 0.8, 0.0, 1.0],
        ],
        indices,
    )
}

#[test]
fn indexed_lod_preserves_base_ranges_and_compacts_visible_source_slots() -> Result<()> {
    let base = quad(vec![0, 1, 2, 0, 2, 3])?;
    let reduced = quad(vec![0, 1, 2])?;
    let invalid = VisibilityLod {
        mesh: reduced.clone(),
        error: f32::NAN,
        draw_counts: vec![3],
    };
    assert!(base.clone().with_lods(vec![6], vec![invalid]).is_err());
    let mesh = base.with_lods(
        vec![6],
        vec![VisibilityLod {
            mesh: reduced,
            error: 0.02,
            draw_counts: vec![3],
        }],
    )?;
    assert_eq!(mesh.indices(), &[0, 1, 2, 0, 2, 3]);
    assert_eq!(mesh.all_indices(), &[0, 1, 2, 0, 2, 3, 4, 5, 6]);
    let instance = |x, half| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, half],
        color: [1.0; 4],
    };
    let residents = super::super::ResidentVisibilityInstances::new(vec![
        instance(0.0, 0.125),
        instance(0.0, 0.5),
        instance(4.0, 0.125),
        instance(-0.2, 0.125),
    ])?;
    let clip = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let camera = VisibilityView::new(clip)?;
    let frame = VisibilityFrame::with_mesh(camera, &mesh, &residents).with_lod_extent(Extent {
        width: 256,
        height: 128,
    });
    let mut bins = VisibilityLodBins::default();
    let (mut compact, mut slots) = (Vec::new(), Vec::new());
    let ranges = bins.partition(frame, None, &mut compact, &mut slots);
    assert_eq!(slots, [1, 0, 3]);
    assert_eq!(ranges.iter().collect::<Vec<_>>(), [(0, 0..1), (1, 1..3)]);
    assert_eq!(mesh.lod_index_range(1, 0, 0..6), 6..9);
    assert_eq!(compact[0].center_half_size[3], 0.5);
    let smaller = frame.with_lod_extent(Extent {
        width: 32,
        height: 32,
    });
    let ranges = bins.partition(smaller, None, &mut compact, &mut slots);
    assert_eq!(slots, [0, 1, 3]);
    assert_eq!(ranges.iter().collect::<Vec<_>>(), [(1, 0..3)]);
    let ranges = bins.partition(frame, Some(&[]), &mut compact, &mut slots);
    assert_eq!(ranges.iter().count(), 0);
    assert!(compact.is_empty() && slots.is_empty());
    Ok(())
}

#[test]
fn mixed_indexed_lods_pack_base_and_detail_ranges_and_keep_independent_thresholds() -> Result<()> {
    let part = |indices| {
        VisibilityMesh::new_textured(
            [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]]
                .map(|[x, y]| VisibilityMaterialVertex {
                    position: [x, y, 0.0],
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    ..Default::default()
                })
                .to_vec(),
            indices,
        )
    };
    let detailed = |error| -> Result<_> {
        part(vec![0, 1, 2, 0, 2, 3])?.with_lods(
            vec![6],
            vec![VisibilityLod {
                mesh: part(vec![0, 1, 2])?,
                error,
                draw_counts: vec![3],
            }],
        )
    };
    let a = detailed(0.03)?;
    let b = detailed(0.11)?;
    let c = part(vec![0, 1, 2])?;
    assert!(
        VisibilityMesh::new_grouped(vec![(a.clone(), vec![3, 3]), (c.clone(), vec![3])]).is_err()
    );
    let mesh = VisibilityMesh::new_grouped(vec![(a, vec![6]), (b, vec![6]), (c, vec![3])])?;
    assert_eq!(mesh.lod_level_count(), 2);
    assert_eq!(mesh.draw_group_ends(), [1, 2, 3]);
    assert_eq!(
        mesh.indices(),
        [0, 1, 2, 0, 2, 3, 8, 9, 10, 8, 10, 11, 16, 17, 18]
    );
    assert_eq!(&mesh.all_indices()[15..], [4, 5, 6, 12, 13, 14]);
    assert_eq!(mesh.lod_index_range(1, 0, 0..6), 15..18);
    assert_eq!(mesh.lod_index_range(1, 1, 6..12), 18..21);
    assert_eq!(mesh.lod_errors_for_group(2).len(), 0);

    let residents = ResidentVisibilityInstances::new_grouped(
        [-0.4, 0.0, 0.4]
            .map(|x| {
                vec![VisibilityInstance {
                    center_half_size: [x, 0.0, 0.5, 0.4],
                    color: [1.0; 4],
                }]
            })
            .into(),
        true,
    )?;
    let clip = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let frame = VisibilityFrame::with_mesh(VisibilityView::new(clip)?, &mesh, &residents)
        .with_lod_extent(Extent {
            width: 64,
            height: 64,
        });
    let mut bins = VisibilityLodBins::default();
    let (mut compact, mut slots) = (Vec::new(), Vec::new());
    let ranges = bins.partition(frame, Some(&[2, 1, 0]), &mut compact, &mut slots);
    assert_eq!(slots, [0, 1, 2]);
    assert_eq!(ranges.iter_for_group(0).collect::<Vec<_>>(), [(1, 0..1)]);
    assert_eq!(ranges.iter_for_group(1).collect::<Vec<_>>(), [(0, 1..2)]);
    assert_eq!(ranges.iter_for_group(2).collect::<Vec<_>>(), [(0, 2..3)]);
    let smaller = frame.with_lod_extent(Extent {
        width: 32,
        height: 32,
    });
    let ranges = bins.partition(smaller, None, &mut compact, &mut slots);
    assert_eq!(ranges.iter_for_group(1).collect::<Vec<_>>(), [(1, 1..2)]);
    let ranges = bins.partition(frame, Some(&[2]), &mut compact, &mut slots);
    assert_eq!(slots, [2]);
    assert_eq!(ranges.iter_for_group(0).count(), 0);
    assert_eq!(ranges.iter_for_group(1).count(), 0);
    assert_eq!(ranges.iter_for_group(2).collect::<Vec<_>>(), [(0, 0..1)]);
    Ok(())
}
