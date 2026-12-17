use super::*;

fn check(view: &VisibilityView, instances: &[VisibilityInstance]) {
    let expected: Vec<_> = instances
        .iter()
        .enumerate()
        .filter_map(|(i, instance)| view.contains(instance).then_some(i as u32))
        .collect();
    let mut ids = vec![u32::MAX];
    view.select(instances, &mut ids);
    assert_eq!(ids, expected);

    let mut poses = vec![VisibilityInstance::zeroed()];
    view.select_instances(instances, &mut poses);
    assert_eq!(poses.len(), ids.len());
    for (pose, slot) in poses.iter().zip(ids) {
        assert_eq!(
            bytemuck::bytes_of(pose),
            bytemuck::bytes_of(&instances[slot as usize])
        );
    }

    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        for capacity in [0, 7, expected.len(), instances.len()] {
            let mut packed = Vec::with_capacity(capacity);
            unsafe { avx2::select(view, instances, &mut packed) };
            assert_eq!(packed, expected);
        }
        let mut direct = Vec::new();
        unsafe { avx2::visit(view, instances, |i| direct.push(i as u32)) };
        assert_eq!(direct, expected);
    }
}

#[test]
fn dense_selection_keeps_source_order_at_all_lane_masks_and_tails() -> Result<()> {
    let view = VisibilityView::new([
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ])?;
    let instances: Vec<_> = (0..256 * 8)
        .map(|i| {
            let touching = (i / 8) & (1 << (i % 8)) != 0;
            let x = if touching {
                1.25_f32
            } else {
                1.25_f32.next_up()
            };
            VisibilityInstance {
                center_half_size: [x, 0., 0., 0.25],
                color: [i as f32, 0., 0., 1.],
            }
        })
        .collect();
    for n in (0..=17).chain(60..=73).chain(2040..=2048) {
        check(&view, &instances[..n]);
    }
    Ok(())
}

#[test]
fn dense_selection_matches_scalar_for_moving_bounds_and_reverse_depth() -> Result<()> {
    let mut state = 17_u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state as f32 / u32::MAX as f32 * 4. - 2.
    };
    let mut instances: Vec<_> = (0..1437)
        .map(|i| VisibilityInstance {
            center_half_size: [next(), next(), next(), next().abs() * 0.1],
            color: [i as f32, 0., 0., 1.],
        })
        .collect();
    for i in 0..16 {
        let (s, c) = (i as f32 * 0.17).sin_cos();
        let view = VisibilityView::new([
            [c, 0., 0., s],
            [0., 1., 0., 0.],
            [-s, 0., 0., c],
            [0., 0., 0.1, 0.],
        ])?;
        check(&view, &instances);
        for instance in instances.iter_mut().step_by(5) {
            instance.center_half_size[0] = next();
        }
    }
    Ok(())
}
