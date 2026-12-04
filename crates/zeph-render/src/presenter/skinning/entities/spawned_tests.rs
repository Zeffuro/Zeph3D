use std::path::Path;

use glam::Mat4;
use zeph_asset::AssetId;
use zeph_scene::Runtime;

use crate::{Project, animation_machine::AnimationMachineClip};

use super::*;

#[test]
fn spawned_skins_share_draws_and_sample_independent_clocks() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&path)?;
    let asset = project
        .shared_animation_asset(&AssetId::parse("anim/gltf-signal-arm")?)
        .context("test rig")?;
    let mut skins = EntitySkins::new(false);
    let mut surfaces = MeshSurfaces::default();
    let style = (ViewStyle::Standard, true);
    let playback = AnimationPlayback {
        looping: false,
        ..Default::default()
    };
    let prepared = skins.prepare(asset.clone(), style, &mut surfaces);
    let placed = skins.bind(prepared, playback, &[], "placed", None)?;
    let materials = surfaces.materials.len();
    let visual = skins.prepare_spawned(asset.clone(), style, &mut surfaces, playback);
    let Visual::SkinnedEntity(slot) = visual else {
        unreachable!()
    };
    assert_eq!(skins.assets.len(), 1);
    assert_eq!(surfaces.materials.len(), materials);

    let mut runtime = Runtime::default();
    let mut instance = |visual| -> Result<_> {
        Ok(DrawInstance {
            entity: runtime.spawn(None, Default::default(), None, Some(visual))?,
            visual,
            transform: Mat4::IDENTITY,
        })
    };
    let early = instance(visual)?;
    let late = instance(visual)?;
    let placed = instance(placed)?;
    assert!(matches!(placed.visual, Visual::SkinnedEntity(0)));
    assert!(skins.start_spawned(placed.entity, 0, 60, None).is_err());
    skins.start_spawned(early.entity, slot, 60, None)?;
    skins.start_spawned(late.entity, slot, 90, None)?;
    assert!(skins.start_spawned(early.entity, slot, 90, None).is_err());

    let vertices = |skins: &mut EntitySkins, instance: &DrawInstance, seconds: f64| -> Result<_> {
        let input = skins.sample(slot, instance, seconds, 9.0, None)?;
        let (vertices, _) = input
            .draw
            .geometry
            .sample(input.asset, input.sample, false)?;
        Ok(vertices.to_vec())
    };
    let newborn = vertices(&mut skins, &late, 1.49)?;
    assert_eq!(newborn, vertices(&mut skins, &late, 1.5)?);
    let early_pose = vertices(&mut skins, &early, 1.75)?;
    let late_pose = vertices(&mut skins, &late, 1.75)?;
    assert_ne!(early_pose, late_pose);
    assert_ne!(newborn, late_pose);
    assert_eq!(late_pose, vertices(&mut skins, &early, 1.25)?);
    #[cfg(any(feature = "luau", feature = "wasm"))]
    {
        let early_clip = skins.spawned_direct_clip(early.entity, 1.75).unwrap();
        let late_clip = skins.spawned_direct_clip(late.entity, 1.75).unwrap();
        assert_eq!(early_clip.name, asset.clip_name(0));
        let duration = asset.clips()[0].duration;
        assert_eq!(early_clip.seconds, 0.75_f32.min(duration));
        assert_eq!(late_clip.seconds, 0.25_f32.min(duration));
        assert_eq!(late_clip.progress, late_clip.seconds / duration);
    }

    let pose = AnimationMachinePose {
        current: AnimationMachineClip {
            clip: 0,
            seconds: 0.25,
            looping: false,
        },
        previous: None,
        weight: 1.0,
    };
    skins.set_spawned_skin_pose(early.entity, pose)?;
    assert_eq!(vertices(&mut skins, &early, 1.75)?, late_pose);
    #[cfg(any(feature = "luau", feature = "wasm"))]
    assert!(skins.spawned_direct_clip(early.entity, 1.75).is_none());
    skins.retire_spawned(&[early.entity]);
    assert!(vertices(&mut skins, &early, 1.75).is_err());
    assert!(skins.set_spawned_skin_pose(early.entity, pose).is_err());
    assert_eq!(vertices(&mut skins, &late, 1.75)?, late_pose);
    let replacement = instance(visual)?;
    skins.start_spawned(replacement.entity, slot, 105, None)?;
    assert_eq!(vertices(&mut skins, &replacement, 1.75)?, newborn);
    Ok(())
}
