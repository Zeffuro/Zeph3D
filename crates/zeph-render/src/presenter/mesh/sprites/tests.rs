use glam::Vec4;
use serde_json::json;

use super::*;
use crate::{EntityScene, SpriteAnimationClip, SpriteFacing, ViewStyle};

#[test]
fn spawned_sprite_draws_and_recycles_each_instance_appearance() -> Result<()> {
    let scene: EntityScene = serde_json::from_value(json!({
        "entities": [{"id":"pickup", "name":"Pickup"}]
    }))?;
    let placement = SpritePlacement::new([2.0, 2.0], SpriteFacing::Fixed, &scene, 0, &[None]);
    let atlas = AssetId::parse("texture/pickup")?;
    let image = AssetId::parse("texture/spark")?;
    let animation = Arc::new(SpriteAnimation {
        initial: "Spin".into(),
        clips: vec![SpriteAnimationClip {
            name: "Spin".into(),
            fps: 2.0,
            frames: vec![
                SpriteAnimationFrame::Atlas([0, 0, 4, 4]),
                SpriteAnimationFrame::Image {
                    texture: image.clone(),
                },
            ],
        }],
    });
    let mut surfaces = MeshSurfaces::default();
    assert!(
        surfaces
            .register_spawnable_animated_sprite(
                atlas.clone(),
                placement,
                Arc::clone(&animation),
                None,
                [2, 2],
            )
            .is_err()
    );
    assert!(surfaces.sprites.is_empty());
    let (visual, mut animator) = surfaces.register_spawnable_animated_sprite(
        atlas.clone(),
        placement,
        Arc::clone(&animation),
        None,
        [8, 8],
    )?;
    let Visual::Sprite(template) = visual else {
        unreachable!();
    };
    let mut runtime = Runtime::default();
    let early = runtime.spawn(None, Default::default(), None, Some(visual))?;
    let late = runtime.spawn(None, Default::default(), None, Some(visual))?;
    surfaces.bind_spawned_sprite(template, early);
    surfaces.bind_spawned_sprite(template, late);
    assert_eq!(
        surfaces.sprite_texture_ids().collect::<Vec<_>>(),
        [&atlas, &image]
    );
    animator.step_with_properties(0.5, |_| false, |_| None, None, None);
    surfaces.set_spawned_sprite_pose(early, animator.pose().current);

    let view = View {
        clip: Mat4::IDENTITY,
        eye: Vec3::Z,
        view_depth: Vec4::Z,
        level_back: Vec3::Z,
        style: ViewStyle::Standard,
        orthographic: true,
    };
    let mut vertices = Vec::new();
    let draw = |surfaces: &MeshSurfaces, entity, vertices: &mut Vec<Vertex>| -> Result<usize> {
        let instance = DrawInstance {
            entity,
            visual,
            transform: Mat4::IDENTITY,
        };
        let range = surfaces.draw_sprite(template as usize, &instance, view, &runtime, vertices)?;
        let SurfaceKind::EntitySprite(slot) = range.kind else {
            unreachable!();
        };
        Ok(slot)
    };
    let early_slot = draw(&surfaces, early, &mut vertices)?;
    let late_slot = draw(&surfaces, late, &mut vertices)?;
    assert_ne!(early_slot, late_slot);
    assert_eq!(
        surfaces.sprites[early_slot]
            .as_ref()
            .unwrap()
            .current_texture(),
        (&image, false)
    );
    assert_eq!(
        surfaces.sprites[late_slot]
            .as_ref()
            .unwrap()
            .current_texture(),
        (&atlas, true)
    );
    let [image_quad, atlas_quad] = vertices.as_chunks::<6>().0 else {
        panic!("one Sprite quad per instance");
    };
    assert!(image_quad.iter().any(|vertex| vertex.uv == [0.0, 0.0]));
    assert!(atlas_quad.iter().all(|vertex| {
        vertex
            .uv
            .iter()
            .all(|value| (0.0625..=0.4375).contains(value))
    }));

    let high_water = surfaces.sprites.len();
    surfaces.retire_spawned_sprite(early);
    assert!(surfaces.sprites[early_slot].is_none());
    assert_eq!(Arc::strong_count(&animation), 3);
    for _ in 0..64 {
        let pickup = runtime.spawn(None, Default::default(), None, Some(visual))?;
        surfaces.bind_spawned_sprite(template, pickup);
        surfaces.set_spawned_sprite_pose(early, animator.pose().current);
        let (slot, appearance) = surfaces.sprite_appearance(template as usize, pickup)?;
        assert_eq!(slot, early_slot);
        assert_eq!(appearance.current_texture(), (&atlas, true));
        surfaces.retire_spawned_sprite(pickup);
    }
    assert_eq!(surfaces.sprites.len(), high_water);
    assert_eq!(surfaces.spawned_sprites.slots.len(), 1);
    assert_eq!(Arc::strong_count(&animation), 3);
    Ok(())
}
