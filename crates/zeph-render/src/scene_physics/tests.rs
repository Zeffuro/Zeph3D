use std::{path::Path, time::Duration};

use anyhow::Result;
use zeph_rhi::Extent;

use crate::{Project, SceneRenderer};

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
