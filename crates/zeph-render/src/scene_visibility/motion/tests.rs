use std::path::Path;

use zeph_rhi::{AlphaMode, Extent};

use super::*;
use crate::{Project, SceneRenderer, SceneTextureCache};

#[test]
fn translation_animation_requires_a_bounded_offset_and_positive_period() {
    let valid = TranslationAnimation {
        offset: [0.0, 0.3, 0.0],
        period_ms: 2400,
    };
    assert!(valid.validate().is_ok());
    for offset in [[0.0; 3], [f32::NAN, 0.0, 0.0], [1.01, 0.0, 0.0]] {
        assert!(TranslationAnimation { offset, ..valid }.validate().is_err());
    }
    assert!(
        TranslationAnimation {
            period_ms: 0,
            ..valid
        }
        .validate()
        .is_err()
    );
}

#[test]
fn moving_indexed_hdr_samples_repeatable_poses_in_stable_slots() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&path)?;
    let index = project.scene_index(Some("moving-indexed-hdr"))?;
    let mut preview = SceneRenderer::new(&project, index)?;
    let mut player = SceneRenderer::new(&project, index)?;
    let mut textures = SceneTextureCache::default();
    let mut handles = zeph_rhi::TextureSlots::default();
    preview.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let sample = |renderer: &mut SceneRenderer, elapsed, preview: bool| {
        let frame = if preview {
            renderer.frame_at_current_pose(&project, extent, elapsed)?
        } else {
            renderer.frame(&project, extent, elapsed)?
        };
        frame.with_textures(&textures, None, |frame| {
            frame.validate()?;
            let batch = frame.visibility.unwrap();
            let mut visible = Vec::new();
            batch.view.select(batch.instances(), &mut visible);
            assert!(!visible.is_empty());
            assert!(frame.lighting.unwrap().uses_cascaded_shadows());
            assert!(frame.draws.iter().any(|draw| draw.alpha == AlphaMode::Mask));
            assert!(
                frame
                    .draws
                    .iter()
                    .any(|draw| draw.alpha == AlphaMode::Opaque)
            );
            Ok((
                *batch.view.clip_from_world(),
                batch.resident_instances().unwrap().clone(),
            ))
        })
    };
    let half_period = Duration::from_millis(1200);
    let (base_view, base) = sample(&mut preview, Duration::ZERO, true)?;
    assert_eq!(base.as_slice().len(), 16);
    preview.frame_at_current_pose(&project, Extent::default(), half_period)?;
    let (moved_view, moved) = sample(&mut preview, half_period, true)?;
    let (_, paused) = sample(&mut preview, half_period, true)?;
    assert_eq!(base_view, moved_view);
    let (source, origin) = base.translation().unwrap();
    let (moved_source, displacement) = moved.translation().unwrap();
    assert_eq!(origin, [0.0; 3]);
    assert_eq!(displacement, [0.22, 0.3, 0.0]);
    assert!(source.same_allocation(moved_source));
    assert_eq!(source.negative_words(), &[0x5a5a]);
    assert!(base.same_motion_slots(&moved));
    assert!(!base.same_allocation(&moved));
    assert!(moved.same_allocation(&paused));

    let (player_view, player_pose) = sample(&mut player, half_period, false)?;
    assert_eq!(player_view, moved_view);
    assert!(!player_pose.same_motion_slots(&moved));
    for (index, ((base, moved), player)) in base
        .as_slice()
        .iter()
        .zip(moved.as_slice())
        .zip(player_pose.as_slice())
        .enumerate()
    {
        let direction = if (index / 4 + index % 4).is_multiple_of(2) {
            1.0
        } else {
            -1.0
        };
        let [x, y, z, half_size] = base.center_half_size;
        assert_eq!(
            moved.center_half_size,
            [x + 0.22 * direction, y + 0.3 * direction, z, half_size]
        );
        assert_eq!(moved.color, base.color);
        assert_eq!(player.center_half_size, moved.center_half_size);
    }
    let (_, cycled) = sample(&mut preview, 2 * half_period, true)?;
    assert!(cycled.same_allocation(&base));
    assert_eq!(cycled.translation().unwrap().1, [0.0; 3]);
    Ok(())
}
