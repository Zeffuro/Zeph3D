use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use zeph_rhi::Extent;

use crate::{EditorCamera, Project, SceneRenderer, geometry::CUBE_VERTICES};

const SIZE: Extent = Extent {
    width: 640,
    height: 480,
};

fn visible_geometry(renderer: &SceneRenderer, vertices: usize) -> usize {
    renderer
        .authored_indexed
        .as_ref()
        .map_or(vertices / CUBE_VERTICES, |batch| {
            let instances = batch.resident_instances();
            (0..instances.len())
                .filter(|&slot| instances.slot_active(slot))
                .count()
        })
}

#[test]
fn first_person_body_hides_only_in_its_game_camera() -> Result<()> {
    for (hdr, indexed) in [(false, false), (true, false), (true, true)] {
        let mut entities = vec![
            json!({"id":"actor","name":"Actor","transform":{"translation":[0,1,0]}}),
            json!({"id":"body","name":"Body","parent":"actor","visual":{"type":"cube"}}),
            json!({"id":"nested","name":"Nested","parent":"body","visual":{"type":"cube"}}),
            json!({"id":"prop","name":"Prop","visual":{"type":"cube"}}),
        ];
        if indexed {
            entities.extend((0..zeph_rhi::MAX_VERTICES / CUBE_VERTICES).map(|index| {
                json!({"id":format!("prop-{index}"),"name":"Prop","visual":{"type":"cube"},
                       "transform":{"translation":[10.0 + index as f32,0,0]}})
            }));
        }
        let mut scene = json!({
            "id":"main","title":"Main","background":[0,0,0], "projection":"perspective",
            "geometry":{"type":"entities","character":{"actor":"actor", "colliders":[],
                "camera":{"look":{"perspective":"first_person"}},"first_person_body":"body"},
                "entities":entities}
        });
        if hdr {
            scene["hdr"] = json!({});
        }
        let manifest = serde_json::to_vec(&json!({"version":1,"title":"Camera Body",
                "default_scene":"main","scenes":[scene]}))?;
        let project = Project::read_manifest(manifest.as_slice())?;
        let mut game = SceneRenderer::new(&project, 0)?;
        let mut scene_view = SceneRenderer::authored(&project, 0)?;
        assert_eq!(game.uses_indexed_entities(), indexed);
        let authored = scene_view
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        let authored = visible_geometry(&scene_view, authored);
        let masked = game
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        assert_eq!(visible_geometry(&game, masked), authored - 2);
        let runtime = game.runtime.as_ref().unwrap();
        let body = game
            .authored_geometry
            .as_ref()
            .unwrap()
            .entities()
            .find_map(|(entity, id)| (id == "body").then_some(entity))
            .unwrap();
        assert!(runtime.extracted_visual_transform(body).is_some());
        assert!(runtime.with_render_world(|world| {
            world
                .instances()
                .iter()
                .any(|instance| instance.entity == body)
        }));

        let alternative = EditorCamera::for_scene(&project.scenes[0]);
        let other_view = game
            .frame_at_current_pose_with_camera(&project, SIZE, Duration::ZERO, &alternative)?
            .vertex_count();
        assert_eq!(visible_geometry(&game, other_view), authored);
        let masked_again = game
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        assert_eq!(visible_geometry(&game, masked_again), authored - 2);
    }
    Ok(())
}
