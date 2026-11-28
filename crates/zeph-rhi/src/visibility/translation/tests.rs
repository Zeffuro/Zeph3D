use super::*;

fn base_at(x: f32, count: usize) -> ResidentVisibilityInstances {
    ResidentVisibilityInstances::new_moving(vec![
        VisibilityInstance {
            center_half_size: [x, 2.0, -3.0, 0.25],
            color: [0.2, 0.5, 0.8, 1.0],
        };
        count
    ])
    .unwrap()
}

#[test]
fn signed_translation_resolves_only_when_cpu_positions_are_read() {
    let base = base_at(1.0, 34);
    let source =
        VisibilityTranslationSource::new(&base, (0..34).map(|i| i == 31 || i == 33)).unwrap();
    assert_eq!(source.negative_words(), &[1 << 31, 1 << 1]);
    let zero = source.translated([0.0; 3]).unwrap();
    assert_eq!(zero.as_slice().as_ptr(), base.as_slice().as_ptr());
    let moved = source.translated([0.5, 1.0, -2.0]).unwrap();
    let InstanceValues::Translated(recipe) = moved.values.as_ref() else {
        panic!("expected a deferred translation");
    };
    assert_eq!(moved.len(), 34);
    assert!(moved.same_motion_slots(&base));
    assert!(recipe.resolved.get().is_none());
    let poses = moved.as_slice();
    assert_eq!(poses[0].center_half_size, [1.5, 3.0, -5.0, 0.25]);
    assert_eq!(poses[31].center_half_size, [0.5, 1.0, -1.0, 0.25]);
    assert_eq!(poses[32].center_half_size, poses[0].center_half_size);
    assert_eq!(poses[33].center_half_size, poses[31].center_half_size);
    assert_eq!(poses[33].color, base.as_slice()[33].color);
    assert_eq!(poses.as_ptr(), moved.clone().as_slice().as_ptr());
    assert!(recipe.resolved.get().is_some());
}

#[test]
fn signed_translation_rejects_bad_masks_and_nonfinite_results() {
    let base = base_at(f32::MAX, 1);
    assert!(VisibilityTranslationSource::new(&base, []).is_err());
    assert!(VisibilityTranslationSource::new(&base, [false, true]).is_err());
    let source = VisibilityTranslationSource::new(&base, [false]).unwrap();
    assert!(source.translated([f32::MAX, 0.0, 0.0]).is_err());
    assert!(source.translated([f32::NAN, 0.0, 0.0]).is_err());
    let moved = source.translated([-f32::MAX, 0.0, 0.0]).unwrap();
    assert_eq!(moved.as_slice()[0].center_half_size[0], 0.0);
    assert!(VisibilityTranslationSource::new(&moved, [true]).is_err());
    let source = VisibilityTranslationSource::new(&base, [true]).unwrap();
    assert!(source.translated([-f32::MAX, 0.0, 0.0]).is_err());
}
