use anyhow::Result;
use glam::Mat4;
use zeph_rhi::{VisibilityFrame, VisibilityInstance, VisibilityView};

const SIDE: usize = 10;
const PALETTE: [[f32; 4]; 5] = [
    [0.12, 0.77, 0.76, 1.0],
    [0.28, 0.42, 0.91, 1.0],
    [0.93, 0.39, 0.64, 1.0],
    [0.99, 0.65, 0.24, 1.0],
    [0.39, 0.83, 0.55, 1.0],
];

static GRID: [VisibilityInstance; SIDE * SIDE] = {
    let mut instances = [const {
        VisibilityInstance {
            center_half_size: [0.0; 4],
            color: [0.0; 4],
        }
    }; SIDE * SIDE];
    let mut index = 0;
    while index < instances.len() {
        let row = index / SIDE;
        let column = index % SIDE;
        let half_size = 0.19 + ((row * 3 + column * 2) % 5) as f32 * 0.04;
        instances[index] = VisibilityInstance {
            center_half_size: [
                (column as f32 - 4.5) * 0.90,
                half_size,
                (row as f32 - 4.5) * 0.90,
                half_size,
            ],
            color: PALETTE[(row / 2 + column / 2) % PALETTE.len()],
        };
        index += 1;
    }
    instances
};

pub(super) fn frame(clip_from_world: Mat4) -> Result<VisibilityFrame<'static>> {
    Ok(VisibilityFrame {
        view: VisibilityView::new(clip_from_world.to_cols_array_2d())?,
        instances: &GRID,
    })
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;

    use super::*;
    use crate::{Project, SceneRenderer};

    #[test]
    fn grid_submits_all_instances_and_uses_the_active_frustum() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("visibility-grid"))?;
        let mut renderer = SceneRenderer::new(&project, index)?;
        let landscape = Extent {
            width: 960,
            height: 600,
        };
        let portrait = Extent {
            width: 600,
            height: 960,
        };
        let sample = |renderer: &mut SceneRenderer, extent| {
            renderer
                .frame(&project, extent, Duration::ZERO)?
                .with_frame(None, |frame| {
                    frame.validate()?;
                    assert!(frame.vertices.is_empty());
                    assert!(frame.draws.is_empty());
                    let visibility = frame.visibility.unwrap();
                    assert_eq!(visibility.instances.len(), 100);
                    assert_eq!(visibility.instances.as_ptr(), GRID.as_ptr());
                    Ok(visibility
                        .instances
                        .iter()
                        .map(|instance| visibility.view.contains(instance))
                        .collect::<Vec<_>>())
                })
        };
        let initial = sample(&mut renderer, landscape)?;
        assert!(initial.contains(&true) && initial.contains(&false));
        assert_ne!(initial, sample(&mut renderer, portrait)?);
        renderer.orbit(0.65, -0.15);
        let orbited = sample(&mut renderer, landscape)?;
        assert_ne!(initial, orbited);
        renderer.zoom(-0.9);
        let zoomed = sample(&mut renderer, landscape)?;
        assert_ne!(orbited, zoomed);
        renderer.toggle_projection();
        let perspective = sample(&mut renderer, landscape)?;
        assert!(perspective.contains(&true) && perspective.contains(&false));
        assert_ne!(zoomed, perspective);
        renderer
            .frame(&project, Extent::default(), Duration::ZERO)?
            .with_frame(None, |frame| {
                frame.validate()?;
                assert!(frame.visibility.is_none());
                Ok(())
            })
    }
}
