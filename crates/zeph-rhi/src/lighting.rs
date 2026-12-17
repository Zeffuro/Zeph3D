use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

pub const SHADOW_SIZE: u32 = 1024;
pub const MAX_LIGHTING_VERTICES: usize = 8192;
pub const MAX_LOCAL_LIGHTS: usize = 8;
pub const LIGHTING_PASSES: usize = 6;
pub const LIGHTING_SHADER: &str = concat!(
    include_str!("../shaders/geometry/coverage.wgsl"),
    include_str!("../shaders/lighting/lighting.wgsl"),
    include_str!("../shaders/lighting/directional_shadow.wgsl"),
    include_str!("../shaders/lighting/local_shadow.wgsl"),
    include_str!("../shaders/lighting/material_decals.wgsl"),
);
pub const LIGHTING_BASE_SHADER: &str = concat!(
    include_str!("../shaders/geometry/coverage.wgsl"),
    include_str!("../shaders/lighting/lighting.wgsl"),
    include_str!("../shaders/lighting/directional_shadow.wgsl"),
    include_str!("../shaders/lighting/local_shadow.wgsl"),
    include_str!("../shaders/lighting/material_decals_disabled.wgsl"),
);
pub const TONEMAP_SHADER: &str = include_str!("../shaders/post_process/tonemap.wgsl");
pub const SCREEN_EDGES_SHADER: &str = include_str!("../shaders/post_process/screen_edges.wgsl");
pub const HDR_OVERLAY_SHADER: &str = concat!(
    include_str!("../shaders/composition/glyph_outline.wgsl"),
    include_str!("../shaders/composition/hdr_overlay.wgsl")
);

mod camera_lights;
mod cascades;
mod material_decals;
pub use material_decals::*;
mod environment;
mod graph;
mod inputs;
mod local_shadow;
mod local_shadow_cache;
pub use cascades::{ShadowCascadeUniform, cascade_tile_size};
pub use environment::*;
pub use graph::*;
pub use inputs::LightingInputs;
pub use local_shadow::*;
pub use local_shadow_cache::{LocalShadowCache, LocalShadowUpdate};

#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct LightingVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub albedo_metallic: [f32; 4],
    pub roughness: f32,
    pub emission: f32,
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct LightingUniforms {
    pub camera_matrix: [[f32; 4]; 4],
    pub light_matrix: [[f32; 4]; 4],
    // The fourth eye component selects an orthographic direction over a world-space position.
    pub eye: [f32; 4],
    pub sun: [f32; 4],
    // Exposure EV, environment selector (built-in 0/1, imported 2/3), view mode, manual sRGB.
    pub settings: [f32; 4],
    // Local light count, disable shadows, then padding.
    pub local_light_count: [u32; 4],
    pub local_lights: [LocalLightUniform; MAX_LOCAL_LIGHTS],
    pub fog: FogUniform,
    pub bloom: [f32; 4],
    pub grade: GradeUniform,
    pub ao: AoUniform,
    pub view_depth: [f32; 4],
    pub height_fog: HeightFogUniform,
    pub shadow_cascades: ShadowCascadeUniform,
    pub local_shadows: LocalShadowUniform,
    pub sky_matrix: [[f32; 4]; 4],
    // The first w stores intensity minus one so zeroed uniforms keep neutral fill.
    pub environment_irradiance: [[f32; 4]; 9],
    pub grade_ranges: [[f32; 4]; 3],
    pub screen_edges: ScreenEdgeUniform,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct ScreenEdgeUniform {
    pub color_opacity: [f32; 4],
    // Pixel width, relative depth threshold, crease angle in degrees, padding.
    pub shape: [f32; 4],
}

impl ScreenEdgeUniform {
    pub fn validate(self) -> Result<()> {
        if self == Self::default() {
            return Ok(());
        }
        let [width, depth, crease, pad] = self.shape;
        ensure!(
            self.color_opacity.iter().all(|n| (0.0..=1.0).contains(n))
                && (1.0..=4.0).contains(&width)
                && width.fract() == 0.0
                && (0.001..=1.0).contains(&depth)
                && (crease == 0.0 || (1.0..=89.0).contains(&crease))
                && pad == 0.0,
            "screen edges need a color and opacity in 0..=1, width in 1..=4 pixels, depth threshold in 0.001..=1, and a crease angle of 0 or 1..=89 degrees"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct AoUniform {
    // World-space radius, intensity, multi-bounce flag, then padding.
    pub settings: [f32; 4],
}

impl AoUniform {
    fn validate(&self) -> Result<()> {
        let [radius, intensity, multi_bounce, padding] = self.settings;
        ensure!(
            (0.0..=4.0).contains(&intensity)
                && ((intensity == 0.0 && radius == 0.0) || (0.1..=4.0).contains(&radius))
                && matches!(multi_bounce, 0.0 | 1.0)
                && padding == 0.0,
            "invalid ambient occlusion uniforms"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct HeightFogUniform {
    pub color_density: [f32; 4],
    // Base world height, density half-height, then padding.
    pub profile: [f32; 4],
}

impl HeightFogUniform {
    fn validate(&self) -> Result<()> {
        let [red, green, blue, density] = self.color_density;
        ensure!((0.0..=4.0).contains(&density), "invalid height fog density");
        if density == 0.0 {
            return Ok(());
        }
        let [base, half, pad0, pad1] = self.profile;
        ensure!(
            [red, green, blue]
                .iter()
                .all(|value| (0.0..=1.0).contains(value))
                && (-10000.0..=10000.0).contains(&base)
                && (0.05..=10000.0).contains(&half)
                && [pad0, pad1] == [0.0; 2],
            "invalid height fog uniforms"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct GradeUniform {
    // RGB gain and the enable flag.
    pub gain: [f32; 4],
    pub contrast_saturation: [f32; 4],
}

impl GradeUniform {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.gain[..3]
                .iter()
                .chain(&self.contrast_saturation[..2])
                .all(|value| (0.0..=2.0).contains(value))
                && matches!(self.gain[3], 0.0 | 1.0)
                && self.contrast_saturation[2..]
                    .iter()
                    .all(|n| (-1.0..=1.0).contains(n)),
            "invalid HDR color grade uniforms"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct FogUniform {
    pub view_depth: [f32; 4],
    pub color_strength: [f32; 4],
    // Near and far view depths, followed by padding.
    pub distance: [f32; 4],
}

impl FogUniform {
    fn validate(&self) -> Result<()> {
        let [red, green, blue, strength] = self.color_strength;
        ensure!((0.0..=1.0).contains(&strength), "invalid fog strength");
        if strength == 0.0 {
            return Ok(());
        }

        let [x, y, z, offset] = self.view_depth;
        let [near, far, pad0, pad1] = self.distance;
        ensure!(
            offset.is_finite()
                && (0.98..=1.02).contains(&(x * x + y * y + z * z))
                && [red, green, blue]
                    .iter()
                    .all(|value| (0.0..=1.0).contains(value))
                && (0.0..=10000.0).contains(&near)
                && (0.0..=10000.0).contains(&far)
                && far - near >= 0.001
                && [pad0, pad1] == [0.0; 2],
            "invalid distance fog uniforms"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct LocalLightUniform {
    pub position_range: [f32; 4],
    pub color_intensity: [f32; 4],
    pub direction_inner_cos: [f32; 4],
    // Outer cone cosine, point (0) or spot (1), one-based first shadow face, padding.
    pub cone: [f32; 4],
}

impl LocalLightUniform {
    fn validate(&self) -> Result<()> {
        let [x, y, z, inner] = self.direction_inner_cos;
        let [outer, kind, _, pad] = self.cone;
        let cone_valid = match kind {
            0.0 => self.direction_inner_cos == [0.0; 4] && outer == 0.0,
            1.0 => {
                (0.98..=1.02).contains(&(x * x + y * y + z * z))
                    && (0.0..inner).contains(&outer)
                    && inner <= 1.0
            }
            _ => false,
        };
        ensure!(
            self.position_range[..3]
                .iter()
                .all(|value| value.abs() <= 10000.0)
                && (0.01..=10000.0).contains(&self.position_range[3])
                && self.color_intensity[..3]
                    .iter()
                    .all(|value| (0.0..=1.0).contains(value))
                && (0.0..=10000.0).contains(&self.color_intensity[3])
                && cone_valid
                && pad == 0.0,
            "invalid local lighting uniforms"
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct LightingFrame<'a> {
    pub vertices: &'a [LightingVertex],
    pub uniforms: LightingUniforms,
    pub environment: Option<crate::TextureHandle>,
    pub radiance_3d: Option<&'a std::sync::Arc<crate::radiance_3d::Plan>>,
    pub material_decals: Option<MaterialDecalFrame<'a>>,
}

impl LightingFrame<'_> {
    pub fn uses_3d_radiance(&self) -> bool {
        self.radiance_3d.is_some() && matches!(self.uniforms.settings[2], 0.0 | 3.0 | 7.0 | 8.0)
    }

    pub fn needs_directional_shadow_depth(&self) -> bool {
        self.uniforms.local_light_count[1] == 0
            && (self.uniforms.sun[3] != 0.0 || matches!(self.uniforms.settings[2], 1.0 | 11.0))
    }

    pub fn shows_sky(&self) -> bool {
        self.environment.is_some() && matches!(self.uniforms.settings[2], 0.0 | 3.0 | 7.0 | 8.0)
    }

    pub fn local_shadow_face_count(&self) -> u32 {
        if matches!(
            self.uniforms.settings[2],
            0.0 | 3.0 | 5.0 | 7.0 | 8.0 | 12.0
        ) {
            self.uniforms.local_shadows.counts[0]
        } else {
            0
        }
    }

    pub fn uses_local_shadows(&self) -> bool {
        self.local_shadow_face_count() != 0
    }

    pub fn shows_world_guides(&self) -> bool {
        matches!(self.uniforms.settings[2], 0.0 | 3.0 | 7.0 | 8.0)
    }

    pub fn shows_particles(&self) -> bool {
        matches!(self.uniforms.settings[2], 0.0 | 3.0 | 7.0 | 8.0)
    }

    pub fn shows_overlay(&self) -> bool {
        matches!(self.uniforms.settings[2], 0.0 | 8.0)
    }

    pub fn uses_bloom(&self) -> bool {
        self.uniforms.bloom[1] > 0.0 && matches!(self.uniforms.settings[2], 0.0 | 3.0 | 7.0 | 8.0)
    }

    pub fn uses_screen_edges(&self) -> bool {
        self.uniforms.settings[2] == 0.0 && self.uniforms.screen_edges.color_opacity[3] > 0.0
    }

    pub fn uses_grade(&self) -> bool {
        self.uniforms.settings[2] == 0.0 && self.uniforms.grade.gain[3] == 1.0
    }

    pub fn uses_ao(&self) -> bool {
        self.uniforms.ao.settings[1] > 0.0
            && matches!(self.uniforms.settings[2], 0.0 | 3.0 | 7.0 | 8.0 | 9.0)
    }

    pub fn uses_height_fog(&self) -> bool {
        self.uniforms.height_fog.color_density[3] > 0.0
            && matches!(self.uniforms.settings[2], 0.0 | 3.0 | 6.0 | 7.0 | 8.0)
    }

    pub fn shade_clear(&self, clear: [f32; 4]) -> [f32; 4] {
        if matches!(
            self.uniforms.settings[2],
            5.0 | 6.0 | 9.0 | 10.0 | 11.0 | 12.0
        ) {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            clear
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.vertices.len() <= MAX_LIGHTING_VERTICES && self.vertices.len().is_multiple_of(3),
            "expected lighting triangles within the submission limit"
        );
        ensure!(
            self.radiance_3d
                .is_none_or(|plan| plan.flat_vertex_count() as usize == self.vertices.len()),
            "3D radiance receiver map does not match the flat HDR vertices"
        );
        for vertex in self.vertices {
            let normal_squared = vertex.normal.iter().map(|value| value * value).sum::<f32>();
            ensure!(
                vertex.position.iter().all(|value| value.is_finite())
                    && (0.98..=1.02).contains(&normal_squared)
                    && vertex
                        .albedo_metallic
                        .iter()
                        .all(|value| (0.0..=1.0).contains(value))
                    && (0.0..=1.0).contains(&vertex.roughness)
                    && (0.0..=32.0).contains(&vertex.emission),
                "invalid lighting vertex"
            );
        }
        let u = &self.uniforms;
        let [ev, environment, debug, encoding] = u.settings;
        let direction_squared = u.sun[..3].iter().map(|value| value * value).sum::<f32>();
        ensure!(
            u.camera_matrix
                .iter()
                .chain(&u.light_matrix)
                .flatten()
                .chain(&u.eye)
                .all(|value| value.is_finite())
                && matches!(u.eye[3], 0.0 | 1.0)
                && (0.98..=1.02).contains(&direction_squared)
                && (0.0..=100.0).contains(&u.sun[3])
                && (-8.0..=8.0).contains(&ev)
                && matches!(environment, 0.0 | 1.0 | 2.0 | 3.0)
                && (environment >= 2.0) == self.environment.is_some()
                && (!self.shows_sky() || u.sky_matrix.iter().flatten().all(|v| v.is_finite()))
                && matches!(
                    debug,
                    0.0 | 1.0 | 2.0 | 3.0 | 4.0 | 5.0 | 6.0 | 7.0 | 8.0 | 9.0 | 10.0 | 11.0 | 12.0
                )
                && matches!(encoding, 0.0 | 1.0),
            "invalid lighting uniforms"
        );
        ensure!(
            (-1.0..=3.0).contains(&u.environment_irradiance[0][3]),
            "invalid environment intensity uniform"
        );
        if environment == 3.0 {
            ensure!(
                u.environment_irradiance
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite())
                    && u.environment_irradiance[1..]
                        .iter()
                        .all(|coefficient| coefficient[3] == 0.0),
                "invalid environment irradiance uniforms"
            );
        }
        let [count, disable_shadows, pad1, pad2] = u.local_light_count;
        let count = count as usize;
        ensure!(
            count <= MAX_LOCAL_LIGHTS && disable_shadows <= 1 && [pad1, pad2] == [0; 2],
            "invalid local lighting count"
        );
        for light in &u.local_lights[..count] {
            light.validate()?;
        }
        u.local_shadows.validate(&u.local_lights[..count])?;
        u.fog.validate()?;
        let [threshold, intensity, pad0, pad1] = u.bloom;
        ensure!(
            (0.0..=100.0).contains(&threshold)
                && (0.0..=4.0).contains(&intensity)
                && pad0 == 0.0
                && pad1 == 0.0,
            "invalid HDR bloom uniforms"
        );
        u.grade.validate()?;
        ensure!(
            u.grade_ranges
                .iter()
                .all(|range| range[..3].iter().all(|n| (-1.0..=0.0).contains(n))
                    && (0.0..=1.0).contains(&range[3]))
                && 1.0 - u.grade_ranges[0][3] - u.grade_ranges[1][3] >= 0.00099,
            "invalid tonal range color filters or levels"
        );
        u.ao.validate()?;
        u.screen_edges.validate()?;
        u.height_fog.validate()?;
        u.shadow_cascades.validate(&u.light_matrix)?;
        if debug == 10.0
            || self.uses_height_fog()
            || self.uses_cascaded_shadows()
            || self.uses_screen_edges()
        {
            let [x, y, z, offset] = u.view_depth;
            ensure!(
                offset.is_finite() && (0.98..=1.02).contains(&(x * x + y * y + z * z)),
                "invalid linear depth view plane"
            );
        }
        if self.uses_height_fog() {
            ensure!(
                u.eye[..3].iter().all(|value| value.abs() <= 1.0e6)
                    && u.view_depth[3].abs() <= 1.0e6,
                "height fog camera outside the supported range"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extent;
    use zeph_render_graph::Usage;

    #[test]
    fn optional_surface_precedes_hdr_sampling_in_all_graph_variants() {
        for offscreen in [true, false] {
            for bloom in [true, false] {
                let steps: Vec<_> = lighting_steps_for_effects(offscreen, bloom, true).collect();
                let surface = steps
                    .iter()
                    .position(|(stage, _)| *stage == LightingStage::Surface)
                    .unwrap();
                let shade = steps
                    .iter()
                    .position(|(stage, _)| *stage == LightingStage::Shade)
                    .unwrap();
                assert!(surface < shade);
                let resource = |id| lighting_resource_for_effects(offscreen, bloom, true, id);
                assert!(steps[surface].1.iter().any(|change| {
                    resource(change.resource) == Some(LightingResource::SurfaceDepth)
                        && change.after == Usage::DepthAttachment
                }));
                assert!(steps[shade].1.iter().any(|change| {
                    resource(change.resource) == Some(LightingResource::SurfacePosition)
                        && change.before == Some(Usage::ColorAttachment)
                        && change.after == Usage::Sampled
                }));
                assert!(
                    !lighting_steps_for_effects(offscreen, bloom, false)
                        .any(|(stage, _)| stage == LightingStage::Surface)
                );
            }
        }
    }

    #[test]
    fn validates_environment_fill_for_presets_and_imported_maps() {
        let mut frame = LightingFrame {
            radiance_3d: None,
            material_decals: None,
            environment: None,
            vertices: &[],
            uniforms: LightingUniforms::zeroed(),
        };
        frame.uniforms.sun[2] = 1.0;
        let handle = crate::TextureSlots::default().insert(());
        for mode in [0.0, 1.0, 2.0, 3.0] {
            frame.uniforms.settings[1] = mode;
            frame.environment = (mode >= 2.0).then_some(handle);
            for offset in [-1.0, 0.0, 3.0] {
                frame.uniforms.environment_irradiance[0][3] = offset;
                frame.validate().unwrap();
            }
            for invalid in [-1.01, 3.01, f32::NAN, f32::INFINITY] {
                frame.uniforms.environment_irradiance[0][3] = invalid;
                assert!(frame.validate().is_err());
            }
        }
        frame.uniforms.environment_irradiance[0][3] = 0.0;
        frame.uniforms.environment_irradiance[1][3] = 0.5;
        assert!(frame.validate().is_err());
    }

    #[test]
    fn validates_ambient_occlusion_and_skips_geometry_for_unrelated_views() {
        let vertices = [LightingVertex {
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        }; 3];
        let mut frame = LightingFrame {
            radiance_3d: None,
            material_decals: None,
            environment: None,
            vertices: &vertices,
            uniforms: LightingUniforms::zeroed(),
        };
        frame.uniforms.sun[2] = 1.0;
        frame.uniforms.ao = AoUniform {
            settings: [1.0, 2.0, 0.0, 0.0],
        };
        frame.uniforms.view_depth = [0.0, 0.0, -1.0, 8.0];
        for mode in 0..=10 {
            frame.uniforms.settings[2] = f32::from(mode as u8);
            assert!(frame.validate().is_ok());
            assert_eq!(frame.uses_ao(), matches!(mode, 0 | 3 | 7 | 8 | 9));
        }
        frame.uniforms.view_depth = [0.0; 4];
        assert!(frame.validate().is_err());
        frame.uniforms.settings[2] = 0.0;
        frame.uniforms.ao.settings[1] = 0.0;
        assert!(!frame.uses_ao() && frame.validate().is_ok());
        frame.uniforms.ao.settings[1] = f32::NAN;
        assert!(frame.validate().is_err());
    }

    #[test]
    fn bloom_is_optional_and_hdr_and_glow_follow_their_producers() {
        assert_eq!(
            bloom_extent(Extent {
                width: 65,
                height: 33
            }),
            Extent {
                width: 17,
                height: 9
            }
        );
        for offscreen in [true, false] {
            assert!(!lighting_steps(offscreen).any(|(stage, _)| stage == LightingStage::Bloom));
            let steps: Vec<_> = lighting_steps_for(offscreen, true).collect();
            assert_eq!(steps[1].0, LightingStage::Shade);
            assert_eq!(steps[2].0, LightingStage::Bloom);
            assert_eq!(steps[3].0, LightingStage::ToneMap);
            for (index, resource) in [(2, LightingResource::Hdr), (3, LightingResource::Bloom)] {
                assert!(steps[index].1.iter().any(|change| {
                    lighting_resource_for(offscreen, true, change.resource) == Some(resource)
                        && change.before == Some(Usage::ColorAttachment)
                        && change.after == Usage::Sampled
                }));
            }
        }
    }

    #[test]
    fn validates_distance_fog_before_submitting_lighting() {
        let vertices = [LightingVertex {
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        }; 3];
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.sun[2] = 1.0;
        uniforms.settings[2] = 6.0;
        let frame = |fog| LightingFrame {
            radiance_3d: None,
            material_decals: None,
            environment: None,
            vertices: &vertices,
            uniforms: LightingUniforms { fog, ..uniforms },
        };
        assert!(frame(FogUniform::default()).validate().is_ok());
        let fog = FogUniform {
            view_depth: [0.0, 0.0, -1.0, 8.0],
            color_strength: [0.2, 0.3, 0.4, 0.5],
            distance: [0.0, 10000.0, 0.0, 0.0],
        };
        assert!(frame(fog).validate().is_ok());
        assert_eq!(frame(fog).shade_clear([0.6; 4]), [0.0, 0.0, 0.0, 1.0]);
        for invalid in [
            FogUniform {
                view_depth: [0.0, 0.0, 2.0, 8.0],
                ..fog
            },
            FogUniform {
                view_depth: [0.0, 0.0, -1.0, f32::NAN],
                ..fog
            },
            FogUniform {
                color_strength: [1.01, 0.3, 0.4, 0.5],
                ..fog
            },
            FogUniform {
                color_strength: [0.2, 0.3, 0.4, f32::NAN],
                ..fog
            },
            FogUniform {
                color_strength: [0.2, 0.3, 0.4, -0.1],
                ..fog
            },
            FogUniform {
                distance: [-1.0, 1.0, 0.0, 0.0],
                ..fog
            },
            FogUniform {
                distance: [0.0, 10000.01, 0.0, 0.0],
                ..fog
            },
            FogUniform {
                distance: [10.0, 9.0, 0.0, 0.0],
                ..fog
            },
            FogUniform {
                distance: [0.0, 0.0005, 0.0, 0.0],
                ..fog
            },
            FogUniform {
                distance: [0.0, 1.0, 0.0, 1.0],
                ..fog
            },
        ] {
            assert!(frame(invalid).validate().is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn validates_active_local_light_fields_and_uniform_layout() {
        assert_eq!(size_of::<LocalLightUniform>(), 64);
        assert_eq!(
            std::mem::offset_of!(LightingUniforms, local_light_count),
            176
        );
        assert_eq!(std::mem::offset_of!(LightingUniforms, local_lights), 192);
        assert_eq!(std::mem::offset_of!(LightingUniforms, fog), 704);
        assert_eq!(size_of::<FogUniform>(), 48);
        assert_eq!(std::mem::offset_of!(LightingUniforms, bloom), 752);
        assert_eq!(std::mem::offset_of!(LightingUniforms, grade), 768);
        assert_eq!(size_of::<GradeUniform>(), 32);
        assert_eq!(size_of::<HeightFogUniform>(), 32);
        assert_eq!(size_of::<ShadowCascadeUniform>(), 96);
        assert_eq!(std::mem::offset_of!(LightingUniforms, local_shadows), 960);
        assert_eq!(std::mem::offset_of!(LightingUniforms, sky_matrix), 1488);
        assert_eq!(
            std::mem::offset_of!(LightingUniforms, environment_irradiance),
            1552
        );
        assert_eq!(std::mem::offset_of!(LightingUniforms, grade_ranges), 1696);
        assert_eq!(size_of::<LightingUniforms>(), 1776);

        let spot = LocalLightUniform {
            position_range: [1.0, 0.0, 0.0, 2.0],
            color_intensity: [1.0, 0.0, 0.5, 3.0],
            direction_inner_cos: [0.0, 0.0, -1.0, 0.9],
            cone: [0.6, 1.0, 0.0, 0.0],
        };
        let point = LocalLightUniform {
            direction_inner_cos: [0.0; 4],
            cone: [0.0; 4],
            ..spot
        };
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.sun[2] = 1.0;
        uniforms.settings[2] = 5.0;
        uniforms.local_light_count[0] = 2;
        uniforms.local_lights[0] = point;
        uniforms.local_lights[1] = spot;
        let vertices = [LightingVertex {
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        }; 3];
        let validate = |uniforms| {
            LightingFrame {
                radiance_3d: None,
                material_decals: None,
                environment: None,
                vertices: &vertices,
                uniforms,
            }
            .validate()
        };
        assert!(validate(uniforms).is_ok());

        for count in [[9, 0, 0, 0], [1, 0, 1, 0]] {
            assert!(
                validate(LightingUniforms {
                    local_light_count: count,
                    ..uniforms
                })
                .is_err()
            );
        }
        for light in [
            LocalLightUniform {
                position_range: [10001.0, 0.0, 0.0, 1.0],
                ..point
            },
            LocalLightUniform {
                position_range: [0.0, 0.0, 0.0, 0.009],
                ..point
            },
            LocalLightUniform {
                color_intensity: [1.01, 0.0, 0.5, 3.0],
                ..point
            },
            LocalLightUniform {
                color_intensity: [1.0, 0.0, 0.5, f32::NAN],
                ..point
            },
            LocalLightUniform {
                direction_inner_cos: [0.0, 0.0, -1.0, 0.0],
                ..point
            },
            LocalLightUniform {
                direction_inner_cos: [0.0, 0.0, -2.0, 0.9],
                ..spot
            },
            LocalLightUniform {
                cone: [0.9, 1.0, 0.0, 0.0],
                ..spot
            },
            LocalLightUniform {
                cone: [0.6, 2.0, 0.0, 0.0],
                ..spot
            },
            LocalLightUniform {
                cone: [0.6, 1.0, 0.0, 1.0],
                ..spot
            },
        ] {
            uniforms.local_lights[1] = light;
            assert!(validate(uniforms).is_err(), "{light:?}");
        }
        uniforms.local_light_count[0] = 1;
        assert!(validate(uniforms).is_ok());
    }

    #[test]
    fn validates_grade_and_selects_it_only_in_lit_mode() {
        let vertices = [LightingVertex {
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        }; 3];
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.sun[2] = 1.0;
        uniforms.bloom[1] = 1.0;
        let mut frame = LightingFrame {
            radiance_3d: None,
            material_decals: None,
            environment: None,
            vertices: &vertices,
            uniforms,
        };
        assert!(frame.validate().is_ok());
        assert!(!frame.uses_grade());

        let grade = GradeUniform {
            gain: [0.0, 1.0, 2.0, 1.0],
            contrast_saturation: [2.0, 0.0, 0.0, 0.0],
        };
        frame.uniforms.grade = grade;
        for mode in 0_u8..=8 {
            frame.uniforms.settings[2] = f32::from(mode);
            assert!(frame.validate().is_ok());
            assert_eq!(frame.uses_grade(), mode == 0);
            assert_eq!(frame.uses_bloom(), matches!(mode, 0 | 3 | 7 | 8));
        }

        for invalid in [
            GradeUniform {
                gain: [0.0, f32::NAN, 1.0, 1.0],
                ..grade
            },
            GradeUniform {
                gain: [0.0, 1.0, 2.01, 1.0],
                ..grade
            },
            GradeUniform {
                gain: [0.0, 1.0, 2.0, 0.5],
                ..grade
            },
            GradeUniform {
                contrast_saturation: [-0.01, 0.0, 0.0, 0.0],
                ..grade
            },
            GradeUniform {
                contrast_saturation: [1.0, f32::INFINITY, 0.0, 0.0],
                ..grade
            },
            GradeUniform {
                contrast_saturation: [1.0, 0.0, 0.0, 1.01],
                ..grade
            },
        ] {
            frame.uniforms.grade = invalid;
            assert!(frame.validate().is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn shadow_hdr_and_output_transitions_follow_their_producers() {
        for offscreen in [true, false] {
            let steps: Vec<_> = lighting_steps(offscreen).collect();
            let (last, last_usage) = if offscreen {
                (LightingStage::Readback, Usage::TransferSource)
            } else {
                (LightingStage::Present, Usage::Present)
            };
            assert_eq!(
                steps.iter().map(|(stage, _)| *stage).collect::<Vec<_>>(),
                [
                    LightingStage::Shadow,
                    LightingStage::Shade,
                    LightingStage::ToneMap,
                    last
                ]
            );
            for (index, role, before, after) in [
                (
                    1,
                    LightingResource::Shadow,
                    Usage::DepthAttachment,
                    Usage::Sampled,
                ),
                (
                    2,
                    LightingResource::Hdr,
                    Usage::ColorAttachment,
                    Usage::Sampled,
                ),
                (
                    3,
                    LightingResource::Output,
                    Usage::ColorAttachment,
                    last_usage,
                ),
            ] {
                assert!(steps[index].1.iter().any(|change| {
                    lighting_resource(offscreen, change.resource) == Some(role)
                        && change.before == Some(before)
                        && change.after == after
                }));
            }
        }
    }
}
