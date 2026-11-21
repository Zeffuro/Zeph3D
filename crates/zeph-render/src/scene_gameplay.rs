use glam::{Mat4, Quat, Vec3};
use zeph_rhi::Vertex;

use crate::{geometry, materials::View};

pub(super) fn track(view: View, vertices: &mut Vec<Vertex>) {
    let mut draw = |center, size, color| {
        let start = vertices.len();
        let model = Mat4::from_scale_rotation_translation(size, Quat::IDENTITY, center);
        geometry::cube(view.clip * model, vertices);
        for vertex in &mut vertices[start..] {
            vertex.color = color;
        }
    };
    draw(
        Vec3::new(0.0, 0.04, 0.0),
        Vec3::new(2.56, 0.13, 0.46),
        [0.09, 0.16, 0.23, 1.0],
    );
    for z in [-0.32, 0.32] {
        draw(
            Vec3::new(0.0, 0.20, z),
            Vec3::new(2.48, 0.037, 0.035),
            [0.25, 0.51, 0.59, 1.0],
        );
    }
    for x in [-2.2, -1.1, 0.0, 1.1, 2.2] {
        draw(
            Vec3::new(x, 0.18, 0.0),
            Vec3::new(0.035, 0.009, 0.26),
            [0.31, 0.60, 0.67, 1.0],
        );
    }
    for x in [-2.44, 2.44] {
        draw(
            Vec3::new(x, 0.27, 0.0),
            Vec3::new(0.076, 0.11, 0.35),
            [0.17, 0.41, 0.47, 1.0],
        );
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use anyhow::Result;
    use zeph_rhi::Extent;

    use crate::{Project, SceneRenderer, materials::SPHERE_VERTICES};

    #[test]
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    #[ignore = "requires native gameplay fixtures in ZEPH_GAMEPLAY_TEST_DIR"]
    fn native_reload_preserves_scene_time_and_actor_position() -> Result<()> {
        use std::{env, path::PathBuf};

        use anyhow::Context;

        let fixtures = PathBuf::from(
            env::var_os("ZEPH_GAMEPLAY_TEST_DIR")
                .context("provide the native fixture directory")?,
        );
        let fixture = |name| {
            fixtures.join(format!(
                "{}{name}{}",
                env::consts::DLL_PREFIX,
                env::consts::DLL_SUFFIX
            ))
        };
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let scene = project.scene_index(Some("gameplay-reload"))?;
        let mut renderer = SceneRenderer::new(&project, scene)?;
        let mut baseline = SceneRenderer::new(&project, scene)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let sample = |renderer: &mut SceneRenderer, tick| -> Result<Vec<_>> {
            let elapsed = Duration::from_nanos(16_666_667) * tick;
            let frame = renderer.frame_at_current_pose(&project, extent, elapsed)?;
            Ok(frame
                .vertices
                .iter()
                .map(|vertex| vertex.clip_position)
                .collect())
        };

        let reload = |renderer: &mut SceneRenderer, name| {
            // These are trusted test fixtures built from this workspace.
            unsafe { renderer.reload_gameplay(&fixture(name)) }
        };
        assert_eq!(reload(&mut renderer, "slow")?, 0);
        for tick in 1..=30 {
            sample(&mut renderer, tick)?;
            sample(&mut baseline, tick)?;
        }
        let before = sample(&mut renderer, 30)?;
        assert_eq!(before, sample(&mut baseline, 30)?);
        for (name, reason) in [
            ("abi-mismatch", "incompatible gameplay ABI"),
            ("invalid-command", "unknown operation"),
        ] {
            let error = reload(&mut renderer, name).unwrap_err();
            assert!(error.to_string().contains(reason), "{error:#}");
            assert_eq!(sample(&mut renderer, 30)?, before);
        }
        let next = sample(&mut renderer, 31)?;
        assert_eq!(next, sample(&mut baseline, 31)?);
        assert_eq!(reload(&mut renderer, "fast")?, 31);
        assert_eq!(sample(&mut renderer, 31)?, next);
        let moved = sample(&mut renderer, 32)?;
        assert_ne!(moved, sample(&mut baseline, 32)?);
        assert_eq!(moved, sample(&mut baseline, 34)?);
        Ok(())
    }

    #[test]
    fn showcase_extracts_matching_track_and_moves_actor_at_fixed_time() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let scene = project.scene_index(Some("gameplay-reload"))?;
        let mut renderer = SceneRenderer::new(&project, scene)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let initial = renderer
            .frame_at_current_pose(&project, extent, Duration::ZERO)?
            .vertices
            .to_vec();
        for step in 1..=4 {
            renderer.frame(&project, extent, Duration::from_millis(step * 25))?;
        }
        let moved = renderer
            .frame_at_current_pose(&project, extent, Duration::from_millis(100))?
            .vertices;
        let actor_start = initial.len() - SPHERE_VERTICES;
        for (start, end) in initial[..actor_start].iter().zip(&moved[..actor_start]) {
            assert_eq!(start.clip_position, end.clip_position);
        }
        for (start, end) in initial[actor_start..].iter().zip(&moved[actor_start..]) {
            assert!(start.clip_position[0] < end.clip_position[0]);
        }
        Ok(())
    }
}
