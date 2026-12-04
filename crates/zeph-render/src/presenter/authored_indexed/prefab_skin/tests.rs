use std::{fs, path::Path, time::Duration};

use serde_json::json;
use zeph_rhi::{Extent, TextureSlots};

use crate::{Project, SceneRenderer, SceneTextureCache};

use super::*;

const SIZE: Extent = Extent {
    width: 640,
    height: 360,
};

fn project(root: &Path, authored_skin: bool) -> Result<Project> {
    let anim = root.join("assets/anim");
    let script = root.join("assets/script");
    fs::create_dir_all(&anim)?;
    fs::create_dir_all(&script)?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase/assets/anim/textured-signal-arm.zasset"),
        anim.join("textured-signal-arm.zasset"),
    )?;
    fs::write(
        script.join("spawn.luau"),
        r#"--@property {"name":"arm","type":"prefab","default":null}
local first, second
return function(tick)
    if tick == 1 then
        first = assert(world.spawn(script.arm, {x=-1,y=0,z=0}))
    elseif tick == 2 then
        second = assert(world.spawn(script.arm, {x=1,y=0,z=0}))
    elseif tick == 5 then
        assert(world.despawn(first))
        assert(world.despawn(second))
    end
    return {}
end
"#,
    )?;
    let rig = json!({"type":"skinned","asset":"anim/textured-signal-arm","playback":{"clip":1}});
    let mut entities = vec![json!({"id":"driver","name":"Driver","components":[
        {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
        "script_property/script/spawn/arm":{"type":"prefab","value":"arm"}}}
    ]})];
    if authored_skin {
        entities.push(json!({"id":"authored","name":"Authored","visual":rig,
                            "transform":{"translation":[0,0,-1]}}));
    }
    let manifest = json!({
        "version":1,"title":"Indexed prefab skin","default_scene":"main",
        "prefabs":{"arm":{"version":1,"entities":[{"id":"arm","name":"Arm","visual":rig}]}},
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"hdr":{},
            "source_mesh_coordinates":true,"geometry":{"type":"entities","entities":entities}}]
    });
    fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
    Project::load(root)
}

fn sample(
    play: &mut SceneRenderer,
    project: &Project,
    textures: &SceneTextureCache,
    millis: u64,
) -> Result<Option<VisibilityMesh>> {
    play.frame_at_current_pose(project, SIZE, Duration::from_millis(millis))?
        .with_textures(textures, None, |frame| {
            frame.validate()?;
            Ok(frame.visibility.map(|visibility| {
                assert!(visibility.has_deforming_geometry());
                visibility.mesh().unwrap().clone()
            }))
        })
}

#[test]
fn indexed_prefab_skins_update_with_the_authored_prefix_and_from_empty() -> Result<()> {
    for authored_skin in [false, true] {
        let scratch = tempfile::tempdir()?;
        let project = project(scratch.path(), authored_skin)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        play.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
        assert_eq!(
            sample(&mut play, &project, &textures, 0)?.is_some(),
            authored_skin
        );
        assert!(sample(&mut play, &project, &textures, 17)?.is_some());

        let paired = sample(&mut play, &project, &textures, 34)?.unwrap();
        let advanced = sample(&mut play, &project, &textures, 68)?.unwrap();
        let batch = play.authored_indexed.as_ref().unwrap();
        let skinned = batch
            .skinned_prefabs
            .as_ref()
            .unwrap()
            .snapshot
            .as_ref()
            .unwrap();
        assert_eq!(skinned.picks.len(), 2);
        assert_eq!(paired.draw_group_ends(), advanced.draw_group_ends());
        assert!(
            !paired
                .material_vertices()
                .unwrap()
                .iter()
                .map(|vertex| vertex.position)
                .eq(advanced
                    .material_vertices()
                    .unwrap()
                    .iter()
                    .map(|vertex| vertex.position))
        );
        assert!(std::ptr::eq(
            paired.wide_indices().unwrap(),
            advanced.wide_indices().unwrap()
        ));
        let authored = batch.mesh.material_vertices().unwrap();
        assert!(
            advanced.material_vertices().unwrap()[..authored.len()]
                .iter()
                .map(|vertex| vertex.position)
                .eq(authored.iter().map(|vertex| vertex.position))
        );
        let view = play.authored_pick_frame(SIZE).unwrap();
        let mesh = advanced.material_vertices().unwrap();
        let indices = advanced.wide_indices().unwrap();
        for pick in &skinned.picks {
            let instance = skinned.instances.instance(pick.slot);
            assert!(
                indices[pick.indices.clone()]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .any(|triangle| {
                        let center = triangle.iter().fold(Vec3::ZERO, |center, &index| {
                            center
                                + Vec3::from_array(
                                    instance.world_position(mesh[index as usize].position, None),
                                )
                        }) / 3.0;
                        let Some(pixel) = view.view().project(center.to_array()) else {
                            return false;
                        };
                        view.closest_covered(pixel, |_, _| None)
                            .is_some_and(|(entity, _)| entity == pick.entity)
                    })
            );
        }

        let repeated = sample(&mut play, &project, &textures, 68)?.unwrap();
        assert!(advanced.same_allocation(&repeated));
        assert_eq!(
            sample(&mut play, &project, &textures, 85)?.is_some(),
            authored_skin
        );
        assert!(
            play.authored_indexed
                .as_ref()
                .unwrap()
                .skinned_prefab_picks()
                .is_empty()
        );
        assert!(play.entity_script_fault("driver").is_none());
    }
    Ok(())
}

#[test]
fn indexed_prefab_decal_receivers_follow_pose_and_retirement() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let project = project(scratch.path(), false)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    play.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;

    let receivers_at = |play: &mut SceneRenderer, millis| -> Result<_> {
        let rendered = sample(play, &project, &textures, millis)?;
        let batch = play.authored_indexed.as_ref().unwrap();
        let members: Vec<_> = batch
            .skinned_prefab_picks()
            .iter()
            .map(|pick| pick.entity)
            .collect();
        assert_eq!(rendered.is_some(), !members.is_empty());
        let mut receivers = Vec::new();
        let extent = Vec3::splat(3.0);
        batch.collect_skin_decal_receivers(Vec3::splat(120.0), extent, [0.0; 4], &mut receivers);
        assert!(receivers.is_empty());
        batch.collect_skin_decal_receivers(Vec3::ZERO, extent, [0.0; 4], &mut receivers);
        Ok((members, receivers))
    };

    let (members, receivers) = receivers_at(&mut play, 0)?;
    assert!(members.is_empty());
    assert!(receivers.is_empty());
    let (members, initial) = receivers_at(&mut play, 34)?;
    let (current_members, advanced) = receivers_at(&mut play, 68)?;
    assert_eq!(members.len(), 2);
    assert_eq!(members, current_members);
    assert_eq!(initial.len(), members.len());
    assert_eq!(advanced.len(), members.len());
    assert!(
        initial
            .iter()
            .zip(&advanced)
            .all(|(before, after)| before != after)
    );
    assert_eq!(receivers_at(&mut play, 68)?, (members, advanced));

    let (members, receivers) = receivers_at(&mut play, 85)?;
    assert!(members.is_empty());
    assert!(receivers.is_empty());
    assert!(play.entity_script_fault("driver").is_none());
    Ok(())
}
