use std::{borrow::Cow, sync::OnceLock};

use glam::Mat4;
use zeph_rhi::{Frame, LightingFrame};

use super::Lighting;

pub(crate) fn requested() -> bool {
    static DEPTH: OnceLock<bool> = OnceLock::new();
    *DEPTH.get_or_init(|| std::env::var_os("ZEPH_AO_INPUT").is_some_and(|s| s == "depth"))
}

impl Lighting {
    pub(crate) fn select_ao_input(&mut self, frame: Frame<'_>, samples: u32, screen_edges: bool) {
        self.ao_inverse = None;
        if samples == 4
            && !screen_edges
            && requested()
            && self.ray_shadows.is_none()
            && frame.visibility.is_some()
            && frame.terrain.is_none()
        {
            self.ao_inverse = frame.lighting.and_then(inverse);
        }
    }

    #[cfg(test)]
    pub(crate) fn reconstructs_ao(&self) -> bool {
        self.ao_inverse.is_some()
    }
}

fn inverse(scene: LightingFrame<'_>) -> Option<[[f32; 4]; 4]> {
    if !scene.vertices.is_empty() || !scene.uses_ao() || scene.uses_screen_edges() {
        return None;
    }
    let camera = Mat4::from_cols_array_2d(&scene.uniforms.camera_matrix);
    let det = camera.determinant();
    if !det.is_finite() || det == 0.0 {
        return None;
    }
    let inv = camera.inverse();
    if !inv.is_finite() || !(camera * inv).abs_diff_eq(Mat4::IDENTITY, 0.001) {
        return None;
    }
    let inv = inv.to_cols_array_2d();
    // Never replace a custom sky transform with the AO reconstruction matrix.
    (!scene.shows_sky() || scene.uniforms.sky_matrix == inv).then_some(inv)
}

fn skip_empty_rings(backend: wgpu::Backend, vendor: u32, mode: Option<&str>) -> bool {
    match mode {
        Some("flat") => false,
        Some("skip-empty") => true,
        _ => backend == wgpu::Backend::Dx12 && vendor == 0x10de,
    }
}

pub(super) fn source(
    source: Cow<'static, str>,
    compact: bool,
    adapter: &wgpu::AdapterInfo,
) -> Cow<'static, str> {
    let mode = std::env::var("ZEPH_AO_RING_MODE");
    let skip_empty = skip_empty_rings(adapter.backend, adapter.vendor, mode.as_deref().ok());
    specialize(source, compact, skip_empty)
}

fn specialize(source: Cow<'static, str>, compact: bool, skip_empty: bool) -> Cow<'static, str> {
    if !compact {
        // A zero-weight ring still advances the sample direction.
        if skip_empty && let Some(at) = source.find("let horizon = height * inverseSqrt(") {
            let mut shader = source.into_owned();
            shader.insert_str(
                at,
                "if !any(contributes) { return AoState(next, state.sum); }\n    ",
            );
            return shader.into();
        }
        return source;
    }
    let mut shader = source.into_owned();
    let start = shader.find("fn ao_sample(").expect("AO sampling function");
    let end = shader[start..].find("\n}").unwrap() + start + 2;
    shader.replace_range(
        start..end,
        include_str!("../../shaders/lighting/ao_depth.wgsl"),
    );
    shader.into()
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;
    use zeph_rhi::{LightingUniforms, TextureSlots};

    use super::*;

    #[test]
    fn ring_specialization_keeps_the_portable_and_depth_paths() {
        use wgpu::Backend::{Dx12, Vulkan};

        assert!(skip_empty_rings(Dx12, 0x10de, None));
        assert!(!skip_empty_rings(Dx12, 0x1002, None));
        assert!(!skip_empty_rings(Vulkan, 0x10de, None));
        assert!(!skip_empty_rings(Dx12, 0x10de, Some("flat")));
        assert!(skip_empty_rings(Vulkan, 0x1002, Some("skip-empty")));
        for src in [zeph_rhi::LIGHTING_SHADER, zeph_rhi::LIGHTING_BASE_SHADER] {
            assert_eq!(specialize(src.into(), false, false), src);
            assert_eq!(
                specialize(src.into(), true, false),
                specialize(src.into(), true, true)
            );
            let shader = specialize(src.into(), false, true);
            let guard = "if !any(contributes) { return AoState(next, state.sum); }";
            assert_eq!(shader.matches(guard).count(), 1);
            let (before, after) = shader.split_once(guard).unwrap();
            assert!(
                before
                    .rsplit_once("fn ao_ring(")
                    .unwrap()
                    .1
                    .contains("let next =")
            );
            assert!(after.trim_start().starts_with("let horizon = height"));
        }
    }

    #[test]
    fn reconstruction_respects_singular_cameras_and_custom_sky_matrices() {
        let mut scene = LightingFrame {
            vertices: &[],
            uniforms: LightingUniforms::zeroed(),
            environment: None,
            radiance_3d: None,
            material_decals: None,
        };
        scene.uniforms.ao.settings = [1., 1., 0., 0.];
        assert!(inverse(scene).is_none());
        let camera = Mat4::perspective_infinite_reverse_rh(0.9, 1.8, 0.1);
        scene.uniforms.camera_matrix = camera.to_cols_array_2d();
        let expected = camera.inverse().to_cols_array_2d();
        assert_eq!(inverse(scene), Some(expected));
        scene.environment = Some(TextureSlots::default().insert(()));
        assert!(inverse(scene).is_none());
        scene.uniforms.sky_matrix = expected;
        assert_eq!(inverse(scene), Some(expected));
        scene.uniforms.ao.settings = [0.; 4];
        assert!(inverse(scene).is_none());
    }
}
