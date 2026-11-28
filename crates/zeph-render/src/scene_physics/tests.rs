use std::{path::Path, time::Duration};

use anyhow::Result;
use zeph_rhi::Extent;

use crate::{PhysicsCollider, Project, Scene, SceneRenderer};

mod layers;

#[test]
fn collider_edit_rolls_back_if_it_exceeds_the_vertex_budget() -> Result<()> {
    let collider = PhysicsCollider::Capsule {
        half_height: 1.0,
        radius: 0.3,
    };
    let body = serde_json::json!({
        "position": [0.0, 0.0, 0.0], "color": [1.0, 1.0, 1.0], "collider": collider
    });
    let mut bodies = vec![body.clone(); 8];
    let original = PhysicsCollider::Box {
        half_extents: [0.2; 3],
    };
    bodies[7]["collider"] = serde_json::to_value(original)?;
    let mut scene: Scene = serde_json::from_value(serde_json::json!({
        "id": "shape-budget", "title": "Shape Budget", "background": [0.0, 0.0, 0.0],
        "geometry": { "type": "physics_3d", "gravity": [0.0, 0.0, 0.0], "bodies": bodies }
    }))?;
    scene.validate()?;
    let error = scene.replace_physics_collider(7, collider).unwrap_err();
    assert!(error.to_string().contains("vertex budget"));
    assert_eq!(scene.physics_collider(7), Some(original));
    scene.validate()?;
    Ok(())
}

#[test]
fn showcase_colliders_follow_fixed_body_motion_in_both_modes() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    for (id, fill, wire, ground) in [("physics-2d", 228, 528, 6), ("physics-3d", 2340, 1224, 36)] {
        let mut scene = SceneRenderer::new(&project, project.scene_index(Some(id))?)?;
        let frame = scene.frame(&project, extent, Duration::ZERO)?;
        assert_eq!(frame.vertices.len(), fill);
        let floor: Vec<_> = frame.vertices[..ground]
            .iter()
            .map(|vertex| vertex.clip_position)
            .collect();
        let start = frame.vertices.last().unwrap().clip_position;
        let later = Duration::from_millis(100);
        let frame = scene.frame(&project, extent, later)?;
        assert!(
            frame.vertices[..ground]
                .iter()
                .zip(floor)
                .all(|(vertex, position)| vertex.clip_position == position),
            "{id} floor moved"
        );
        assert_ne!(
            frame.vertices.last().unwrap().clip_position,
            start,
            "{id} body failed to fall"
        );
        scene.toggle_collider_debug();
        let frame = scene.frame(&project, extent, later)?;
        assert_eq!(frame.vertices.len(), wire);
        assert!(
            frame
                .vertices
                .iter()
                .all(|v| v.clip_position.iter().all(|f| f.is_finite()))
        );
    }
    Ok(())
}
