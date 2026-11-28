use std::time::Duration;

use anyhow::Result;
use zeph_rhi::{Extent, ResidentVisibilityInstances, VisibilityMesh};

use crate::{
    EntityTransform, Geometry, Project, SceneRenderer,
    editing::{EditCommand, EditSession},
};

const SCENE: &[u8] = br#"{
    "version":1,"title":"Preview","default_scene":"preview",
    "scenes":[{"id":"preview","title":"Preview","background":[0,0,0],
        "hdr":{"sun_direction":[0.3,1.0,0.2],"shadow_cascades":{}},
        "geometry":{"type":"entities","editor_states":{"hidden":{"hidden":true}},
            "entities":[
                {"id":"parent","name":"Parent","transform":{
                    "translation":[0.125,0.25,0.125],"rotation_degrees":[0,33,12],"scale":[1.25,0.9,1.5]}},
                {"id":"branch","name":"Branch","parent":"parent"},
                {"id":"nested","name":"Nested","parent":"branch","transform":{
                    "translation":[0.15,0.1,0.1],"rotation_degrees":[11,4,0],"scale":[0.8,1,1]}},
                {"id":"prop","name":"Prop","parent":"nested","visual":{"type":"cube"},
                    "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":0.1,"z":0.2}}]},
                {"id":"hidden","name":"Hidden","parent":"branch","visual":{"type":"cube"},
                    "transform":{"translation":[100,0,0]}},
                {"id":"peer","name":"Peer","visual":{"type":"cube"},"transform":{"translation":[-3,0,0]}},
                {"id":"anchor","name":"Anchor","visual":{"type":"cube"},"transform":{"translation":[0,0,-6]}},
                {"id":"grass","name":"Grass","visual":{"type":"cube"},"transform":{"translation":[5,0,0]},
                    "components":[{"type":"zeph/foliage-wind","version":1,
                                   "fields":{"x":0.25,"z":0.2,"frequency":1.0}},
                                  {"type":"zeph/foliage-density","version":1,
                                   "fields":{"near":1.0,"far":2.0,"far_density":0.0}}]}
            ]}}]
}"#;
const EXTENT: Extent = Extent {
    width: 960,
    height: 600,
};

struct Sample {
    mesh: VisibilityMesh,
    placements: ResidentVisibilityInstances,
    light: [[f32; 4]; 4],
    far_light: [[f32; 4]; 4],
}

fn sample(renderer: &mut SceneRenderer, project: &Project, time: Duration) -> Result<Sample> {
    let frame = renderer.frame_at_current_pose(project, EXTENT, time)?;
    let batch = frame.visibility.unwrap();
    batch.validate()?;
    let lighting = frame.lighting.unwrap().uniforms;
    Ok(Sample {
        mesh: batch.mesh().unwrap().clone(),
        placements: batch.resident_instances().unwrap().clone(),
        light: lighting.light_matrix,
        far_light: lighting.shadow_cascades.far_matrix,
    })
}

fn set_translation(id: &str, translation: [f32; 3]) -> EditCommand {
    EditCommand::SetEntityTransform {
        scene: "preview".into(),
        entity: id.into(),
        transform: EntityTransform {
            translation,
            ..Default::default()
        },
    }
}

fn slot(renderer: &SceneRenderer, id: &str) -> usize {
    let authored = renderer.authored_geometry.as_ref().unwrap();
    renderer
        .authored_indexed
        .as_ref()
        .unwrap()
        .picks
        .iter()
        .find(|pick| authored.name(pick.entity) == Some(id))
        .unwrap()
        .slot
}

fn assert_rebuilt(actual: &Sample, expected: &Sample) {
    assert_eq!(
        actual.placements.group_ends(),
        expected.placements.group_ends()
    );
    assert!(
        actual
            .placements
            .as_slice()
            .iter()
            .map(|pose| pose.center_half_size)
            .eq(expected
                .placements
                .as_slice()
                .iter()
                .map(|pose| pose.center_half_size))
    );
    assert_eq!(actual.light, expected.light);
    assert_eq!(actual.far_light, expected.far_light);
}

#[test]
fn indexed_translation_retains_geometry_and_matches_rebuild_for_accepted_root_edits() -> Result<()>
{
    let mut edit = EditSession::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    assert!(
        !SceneRenderer::new(edit.project(), 0)?
            .begin_indexed_translation(edit.project(), &["branch"])?
    );
    assert!(!renderer.begin_indexed_translation(edit.project(), &["hidden"])?);
    renderer.capture_viewport_projection(true);
    let time = Duration::from_millis(250);
    let before = sample(&mut renderer, edit.project(), time)?;
    assert_eq!(before.placements.len(), 4);
    let prop = slot(&renderer, "prop");
    let peer = slot(&renderer, "peer");
    let grass = slot(&renderer, "grass");
    let anchor = slot(&renderer, "anchor");
    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["branch", "peer"])?);
    assert!(
        sample(&mut renderer, edit.project(), time)?
            .placements
            .same_allocation(&before.placements)
    );

    for translation in [[0.35, 0.1, -0.55], [-0.3, 0.15, 0.4], [0.0; 3]] {
        edit.preview_transaction([
            set_translation("branch", translation),
            set_translation("peer", [-3.0, 0.0, translation[0]]),
        ])?;
        renderer.update_indexed_translation(edit.project())?;
        let current = sample(&mut renderer, edit.project(), time)?;
        assert!(current.mesh.same_allocation(&before.mesh));
        assert!(current.placements.same_motion_slots(&before.placements));
        let partition = current.placements.motion_partition().unwrap();
        assert!(
            [prop, peer, grass]
                .into_iter()
                .all(|slot| partition.is_moving(slot))
        );
        assert!(!partition.is_moving(anchor));
        assert_eq!(
            current.placements.as_slice()[grass].center_half_size,
            before.placements.as_slice()[grass].center_half_size,
        );
        assert_eq!(
            renderer
                .authored_translations()
                .find(|&(id, _)| id == "branch")
                .unwrap()
                .1,
            translation
        );
        let mut rebuilt = SceneRenderer::authored(edit.project(), 0)?;
        let expected = sample(&mut rebuilt, edit.project(), time)?;
        assert_rebuilt(&current, &expected);
        assert_eq!(slot(&rebuilt, "prop"), prop);
        let [x, y, z, _] = current.placements.as_slice()[prop].center_half_size;
        let cursor = renderer
            .captured_viewport_projection()
            .unwrap()
            .project([x, y, z])
            .unwrap();
        assert_eq!(
            renderer.authored_pick_frame(EXTENT).unwrap().pick(cursor),
            Some("prop")
        );
        assert_eq!(
            rebuilt.authored_pick_frame(EXTENT).unwrap().pick(cursor),
            Some("prop")
        );

        renderer.update_indexed_translation(edit.project())?;
        assert!(
            sample(&mut renderer, edit.project(), time)?
                .placements
                .same_allocation(&current.placements)
        );
    }
    let accepted = sample(&mut renderer, edit.project(), time)?;
    let mut invalid = Project::read_manifest(SCENE)?;
    let Geometry::Entities(entities) = &mut invalid.scenes[0].geometry else {
        unreachable!()
    };
    entities
        .entities
        .iter_mut()
        .find(|entity| entity.id == "branch")
        .unwrap()
        .transform
        .translation[0] = 3.0;
    entities
        .entities
        .iter_mut()
        .find(|entity| entity.id == "peer")
        .unwrap()
        .transform
        .translation[0] = f32::NAN;
    assert!(renderer.update_indexed_translation(&invalid).is_err());
    let retained = sample(&mut renderer, edit.project(), time)?;
    assert!(retained.placements.same_allocation(&accepted.placements));
    assert_eq!(retained.light, accepted.light);
    assert_eq!(
        renderer
            .authored_translations()
            .find(|&(id, _)| id == "branch")
            .unwrap()
            .1,
        [0.0; 3]
    );
    edit.cancel_transaction()?;
    Ok(())
}

#[test]
fn finishing_indexed_translation_restores_wind_and_matches_both_transaction_outcomes() -> Result<()>
{
    let mut edit = EditSession::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let wind_slot = slot(&renderer, "grass");
    let peer = slot(&renderer, "peer");
    let time = Duration::from_millis(250);
    let before = sample(&mut renderer, edit.project(), time)?;

    for (commit, translation) in [(true, [-2.0, 0.0, 0.3]), (false, [-1.0, 0.0, 0.3])] {
        edit.begin_transaction()?;
        assert!(renderer.begin_indexed_translation(edit.project(), &["peer"])?);
        edit.preview_transaction([set_translation("peer", translation)])?;
        if commit {
            assert!(edit.commit_transaction()?);
        } else {
            renderer.update_indexed_translation(edit.project())?;
            edit.cancel_transaction()?;
        }
        renderer.finish_indexed_translation(edit.project())?;
        let current = sample(&mut renderer, edit.project(), time)?;
        let mut rebuilt = SceneRenderer::authored(edit.project(), 0)?;
        let expected = sample(&mut rebuilt, edit.project(), time)?;
        assert_rebuilt(&current, &expected);
        assert!(current.mesh.same_allocation(&before.mesh));
        let partition = current.placements.motion_partition().unwrap();
        assert!(partition.is_moving(wind_slot));
        assert!(!partition.is_moving(peer));
        assert!(!current.placements.shares_static_poses(&before.placements));
    }
    assert_eq!(
        renderer
            .authored_translations()
            .find(|&(id, _)| id == "peer")
            .unwrap()
            .1,
        [-2.0, 0.0, 0.3]
    );
    Ok(())
}

#[test]
fn indexed_translation_updates_density_anchors_and_keeps_wind_phase() -> Result<()> {
    let mut edit = EditSession::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let grass = slot(&renderer, "grass");
    let time = Duration::from_millis(330);
    let before = sample(&mut renderer, edit.project(), time)?;
    let eye = [0.0, 0.0, 4.0, 1.0];
    assert!(!before.placements.camera_distance_visible(grass, &eye));
    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["grass"])?);
    edit.preview_transaction([set_translation("grass", [0.0, 0.0, 4.0])])?;
    renderer.update_indexed_translation(edit.project())?;
    let after = sample(&mut renderer, edit.project(), time)?;
    assert!(after.mesh.same_allocation(&before.mesh));
    assert!(after.placements.shares_static_poses(&before.placements));
    assert!(after.placements.camera_distance_visible(grass, &eye));
    assert!(!before.placements.camera_distance_visible(grass, &eye));
    assert!(!after.placements.same_motion_slots(&before.placements));
    let mut rebuilt = SceneRenderer::authored(edit.project(), 0)?;
    for time in [time, time + Duration::from_millis(140)] {
        assert_rebuilt(
            &sample(&mut renderer, edit.project(), time)?,
            &sample(&mut rebuilt, edit.project(), time)?,
        );
    }
    Ok(())
}

#[test]
fn indexed_translation_seeds_motion_slots_for_a_static_scene() -> Result<()> {
    let mut manifest: serde_json::Value = serde_json::from_slice(SCENE)?;
    manifest["scenes"][0]["source_mesh_coordinates"] = true.into();
    manifest["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .pop();
    let bytes = serde_json::to_vec(&manifest)?;
    let mut edit = EditSession::read_manifest(bytes.as_slice())?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let time = Duration::ZERO;
    let before = sample(&mut renderer, edit.project(), time)?;
    assert!(!before.placements.has_motion_slots());
    edit.begin_transaction()?;
    assert!(renderer.begin_indexed_translation(edit.project(), &["peer"])?);
    let mut previous = None;
    for translation in [[-2.0, 0.25, 0.5], [-2.5, 0.5, -0.5]] {
        edit.preview_transaction([set_translation("peer", translation)])?;
        renderer.update_indexed_translation(edit.project())?;
        let current = sample(&mut renderer, edit.project(), time)?;
        assert!(current.mesh.same_allocation(&before.mesh));
        assert!(current.placements.has_motion_slots());
        if let Some(previous) = &previous {
            assert!(current.placements.same_motion_slots(previous));
            assert!(current.placements.shares_static_poses(previous));
        }
        let mut rebuilt = SceneRenderer::authored(edit.project(), 0)?;
        assert_rebuilt(&current, &sample(&mut rebuilt, edit.project(), time)?);
        previous = Some(current.placements);
    }
    Ok(())
}

#[test]
fn committed_indexed_translation_matches_rebuild_for_multiple_roots_and_wind() -> Result<()> {
    let mut edit = EditSession::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    renderer.capture_viewport_projection(true);
    let prop = slot(&renderer, "prop");
    let peer = slot(&renderer, "peer");
    let grass = slot(&renderer, "grass");
    let eye = [3.0, 0.0, 4.0, 1.0];
    let time = Duration::from_millis(330);
    let before = sample(&mut renderer, edit.project(), time)?;
    assert!(!before.placements.camera_distance_visible(grass, &eye));
    let roots = [
        ("branch", EntityTransform::default()),
        (
            "peer",
            EntityTransform {
                translation: [-3.0, 0.0, 0.0],
                ..Default::default()
            },
        ),
        (
            "grass",
            EntityTransform {
                translation: [5.0, 0.0, 0.0],
                ..Default::default()
            },
        ),
    ];

    edit.begin_transaction()?;
    edit.preview_transaction([
        set_translation("branch", [0.35, 0.1, -0.55]),
        set_translation("peer", [-3.0, 0.0, 0.3]),
        set_translation("grass", [3.0, 0.0, 4.0]),
    ])?;
    assert!(edit.commit_transaction()?);
    assert!(renderer.apply_indexed_translation(edit.project(), &roots)?);
    assert!(
        renderer
            .authored_indexed
            .as_ref()
            .unwrap()
            .translation
            .is_none()
    );

    let mut rebuilt = SceneRenderer::authored(edit.project(), 0)?;
    for time in [time, time + Duration::from_millis(140)] {
        let current = sample(&mut renderer, edit.project(), time)?;
        assert_rebuilt(&current, &sample(&mut rebuilt, edit.project(), time)?);
        assert!(current.mesh.same_allocation(&before.mesh));
        assert!(current.placements.camera_distance_visible(grass, &eye));
        let partition = current.placements.motion_partition().unwrap();
        assert!(partition.is_moving(grass));
        assert!(!partition.is_moving(prop) && !partition.is_moving(peer));
        let [x, y, z, _] = current.placements.as_slice()[prop].center_half_size;
        let cursor = renderer
            .captured_viewport_projection()
            .unwrap()
            .project([x, y, z])
            .unwrap();
        assert_eq!(
            renderer.authored_pick_frame(EXTENT).unwrap().pick(cursor),
            Some("prop")
        );
        assert_eq!(
            rebuilt.authored_pick_frame(EXTENT).unwrap().pick(cursor),
            Some("prop")
        );
    }
    let accepted = sample(
        &mut renderer,
        edit.project(),
        time + Duration::from_millis(140),
    )?;
    assert!(
        renderer
            .apply_indexed_translation(edit.project(), &roots)
            .is_err()
    );
    let retained = sample(
        &mut renderer,
        edit.project(),
        time + Duration::from_millis(140),
    )?;
    assert!(retained.placements.same_allocation(&accepted.placements));
    Ok(())
}

#[test]
fn committed_indexed_translation_rejects_stale_or_nontranslation_edits() -> Result<()> {
    let mut edit = EditSession::read_manifest(SCENE)?;
    let mut renderer = SceneRenderer::authored(edit.project(), 0)?;
    let root = ("branch", EntityTransform::default());
    let time = Duration::from_millis(250);
    let before = sample(&mut renderer, edit.project(), time)?;
    assert!(!renderer.apply_indexed_translation(edit.project(), &[])?);
    assert!(
        !SceneRenderer::new(edit.project(), 0)?
            .apply_indexed_translation(edit.project(), &[root])?
    );
    assert!(
        renderer
            .apply_indexed_translation(edit.project(), &[root, root])
            .is_err()
    );
    assert!(
        renderer
            .apply_indexed_translation(edit.project(), &[("absent", EntityTransform::default())])
            .is_err()
    );

    for transform in [
        EntityTransform {
            scale: [-1.0, 1.0, 1.0],
            ..Default::default()
        },
        EntityTransform {
            rotation_degrees: [0.0, 5.0, 0.0],
            ..Default::default()
        },
    ] {
        edit.execute(EditCommand::SetEntityTransform {
            scene: "preview".into(),
            entity: "branch".into(),
            transform,
        })?;
        assert!(
            renderer
                .apply_indexed_translation(edit.project(), &[root])
                .is_err()
        );
        edit.execute(EditCommand::Undo {})?;
    }
    edit.execute(EditCommand::DeleteEntity {
        scene: "preview".into(),
        entity: "anchor".into(),
    })?;
    assert!(
        renderer
            .apply_indexed_translation(edit.project(), &[root])
            .is_err()
    );
    edit.execute(EditCommand::Undo {})?;
    let after = sample(&mut renderer, edit.project(), time)?;
    assert!(after.placements.same_allocation(&before.placements));
    assert!(after.mesh.same_allocation(&before.mesh));
    assert!(
        renderer
            .authored_indexed
            .as_ref()
            .unwrap()
            .translation
            .is_none()
    );
    Ok(())
}
