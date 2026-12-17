use std::{collections::HashSet, sync::Arc};

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_rhi::{
    AoUniform, FogUniform, LightingFrame, LightingUniforms, LightingVertex, LocalLightUniform,
    MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_FACES, ShadowCascadeUniform, radiance_3d,
};
use zeph_scene::{EntityId, Runtime};

use crate::{Geometry, Project, Scene, ViewStyle, materials::View};

mod ambient_occlusion;
mod boxes;
mod cascades;
mod effects;
mod grade;
mod height_fog;
mod local_lights;
mod local_shadow;
mod mesh;
mod preview;
mod probe;
mod radiance;
mod screen_edges;
pub use ambient_occlusion::AmbientOcclusionSettings;
use boxes::LightingBox;
use cascades::{CasterBounds, ShadowCascades, sun_up};
pub use cascades::{ShadowCascadeSettings, ShadowFilter};
pub use effects::SceneEffects;
pub use grade::{ColorBalance, GradeSettings};
pub use height_fog::HeightFogSettings;
use local_lights::PreparedLocalLights;
pub(crate) use mesh::{LightingMesh, MaterialPrimitive, append_flat};
pub use preview::SunPreview;
pub use radiance::RadianceCascades;
pub use screen_edges::ScreenEdgeSettings;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LightingEnvironment {
    #[default]
    Studio,
    Courtyard,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LightingView {
    #[default]
    Lit,
    Shadow,
    Normals,
    Linear,
    Environment,
    LocalLights,
    Fog,
    Bloom,
    Ungraded,
    AmbientOcclusion,
    LinearDepth,
    ShadowCascades,
    LocalShadows,
}

impl LightingView {
    const fn code(self) -> f32 {
        match self {
            Self::Lit => 0.0,
            Self::Shadow => 1.0,
            Self::Normals => 2.0,
            Self::Linear => 3.0,
            Self::Environment => 4.0,
            Self::LocalLights => 5.0,
            Self::Fog => 6.0,
            Self::Bloom => 7.0,
            Self::Ungraded => 8.0,
            Self::AmbientOcclusion => 9.0,
            Self::LinearDepth => 10.0,
            Self::ShadowCascades => 11.0,
            Self::LocalShadows => 12.0,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Lit => Self::Shadow,
            Self::Shadow => Self::Normals,
            Self::Normals => Self::Linear,
            Self::Linear => Self::Environment,
            Self::Environment => Self::LocalLights,
            Self::LocalLights => Self::Fog,
            Self::Fog => Self::Bloom,
            Self::Bloom => Self::Ungraded,
            Self::Ungraded => Self::AmbientOcclusion,
            Self::AmbientOcclusion => Self::LinearDepth,
            Self::LinearDepth => Self::ShadowCascades,
            Self::ShadowCascades => Self::LocalShadows,
            Self::LocalShadows => Self::Lit,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalLight {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<String>,
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    #[serde(default = "light_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub casts_shadows: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<SpotCone>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SpotCone {
    pub direction: [f32; 3],
    pub inner_degrees: f32,
    pub outer_degrees: f32,
}

const fn light_enabled() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FogSettings {
    #[serde(default = "light_enabled")]
    pub enabled: bool,
    pub color: [f32; 3],
    pub near: f32,
    pub far: f32,
    #[serde(default = "full_strength")]
    pub strength: f32,
}

const fn full_strength() -> f32 {
    1.0
}

impl FogSettings {
    pub(super) fn validate(self) -> Result<()> {
        ensure!(
            self.color
                .into_iter()
                .all(|value| (0.0..=1.0).contains(&value)),
            "fog color must be in 0..=1"
        );
        ensure!(
            self.near >= 0.0 && self.far <= 10_000.0 && self.far - self.near >= 0.001,
            "fog distances must satisfy 0 <= near < far <= 10000 with a gap of at least 0.001"
        );
        ensure!(
            (0.0..=1.0).contains(&self.strength),
            "fog strength must be in 0..=1"
        );
        Ok(())
    }

    pub(super) fn same_authored_value(self, other: Self) -> bool {
        self.enabled == other.enabled
            && self.color.map(f32::to_bits) == other.color.map(f32::to_bits)
            && self.near.to_bits() == other.near.to_bits()
            && self.far.to_bits() == other.far.to_bits()
            && self.strength.to_bits() == other.strength.to_bits()
    }

    fn uniform(self, camera: View) -> FogUniform {
        let [r, g, b] = self.color;
        FogUniform {
            view_depth: camera.view_depth.to_array(),
            color_strength: [r, g, b, self.strength],
            distance: [self.near, self.far, 0.0, 0.0],
        }
    }
}

impl LocalLight {
    pub fn validate_list(lights: &[Self]) -> Result<()> {
        validate_local_lights(lights)
    }

    pub fn attached_world_pose(&self, world_from_anchor: Mat4) -> Option<(Vec3, Option<Vec3>)> {
        let uniform = local_lights::resolve(self, self.uniform(), world_from_anchor)?;
        let [x, y, z, _] = uniform.position_range;
        let [dx, dy, dz, _] = uniform.direction_inner_cos;
        Some((
            Vec3::new(x, y, z),
            self.spot.as_ref().map(|_| Vec3::new(dx, dy, dz)),
        ))
    }

    pub(super) fn same_authored_value(&self, other: &Self) -> bool {
        self.name == other.name
            && self.attached_to == other.attached_to
            && self.position.map(f32::to_bits) == other.position.map(f32::to_bits)
            && self.color.map(f32::to_bits) == other.color.map(f32::to_bits)
            && self.intensity.to_bits() == other.intensity.to_bits()
            && self.range.to_bits() == other.range.to_bits()
            && self.enabled == other.enabled
            && self.casts_shadows == other.casts_shadows
            && match (&self.spot, &other.spot) {
                (Some(a), Some(b)) => {
                    a.direction.map(f32::to_bits) == b.direction.map(f32::to_bits)
                        && a.inner_degrees.to_bits() == b.inner_degrees.to_bits()
                        && a.outer_degrees.to_bits() == b.outer_degrees.to_bits()
                }
                (None, None) => true,
                _ => false,
            }
    }

    fn uniform(&self) -> LocalLightUniform {
        let mut uniform = LocalLightUniform {
            position_range: Vec3::from_array(self.position)
                .extend(self.range)
                .to_array(),
            color_intensity: Vec3::from_array(self.color)
                .extend(self.intensity)
                .to_array(),
            ..Default::default()
        };
        if let Some(spot) = &self.spot {
            // Scaling first also preserves directions with subnormal components.
            let scale = Vec3::from_array(spot.direction).abs().max_element();
            let direction = Vec3::from_array(spot.direction.map(|value| value / scale)).normalize();
            let [inner, outer] = spot.cosines();
            uniform.direction_inner_cos = direction.extend(inner).to_array();
            uniform.cone = [outer, 1.0, 0.0, 0.0];
        }
        uniform
    }
}

impl SpotCone {
    fn cosines(&self) -> [f32; 2] {
        [self.inner_degrees, self.outer_degrees]
            .map(|degrees| f64::from(degrees).to_radians().cos() as f32)
    }
}

pub(super) fn validate_local_lights(lights: &[LocalLight]) -> Result<()> {
    ensure!(
        lights.len() <= MAX_LOCAL_LIGHTS,
        "lighting scenes support at most {MAX_LOCAL_LIGHTS} local lights"
    );
    let bounded = |value| (-10_000.0..=10_000.0).contains(&value);
    let mut names = HashSet::new();
    let mut shadow_faces = 0;
    for light in lights {
        let name = &light.name;
        ensure!(
            !name.trim().is_empty() && name.len() <= 64,
            "local light names must be nonempty and at most 64 bytes"
        );
        ensure!(names.insert(name), "duplicate local light name {name:?}");
        ensure!(
            light.position.into_iter().all(bounded),
            "local light {name:?} position must be within -10000..=10000"
        );
        ensure!(
            light
                .color
                .into_iter()
                .all(|value| (0.0..=1.0).contains(&value)),
            "local light {name:?} color must be in 0..=1"
        );
        ensure!(
            (0.0..=10_000.0).contains(&light.intensity),
            "local light {name:?} intensity must be in 0..=10000"
        );
        ensure!(
            (0.01..=10_000.0).contains(&light.range),
            "local light {name:?} range must be in 0.01..=10000"
        );
        if let Some(spot) = &light.spot {
            ensure!(
                spot.direction.into_iter().all(bounded) && spot.direction != [0.0; 3],
                "spot light {name:?} needs a nonzero direction within -10000..=10000"
            );
            let [inner, outer] = spot.cosines();
            ensure!(
                spot.inner_degrees >= 0.0
                    && spot.inner_degrees < spot.outer_degrees
                    && spot.outer_degrees < 90.0
                    && inner > outer,
                "spot light {name:?} needs distinct cone cosines and 0 <= inner < outer < 90 degrees"
            );
        }
        shadow_faces += light.shadow_face_count();
    }
    ensure!(
        shadow_faces <= MAX_LOCAL_SHADOW_FACES,
        "enabled local shadows need {shadow_faces} faces and the atlas supports {MAX_LOCAL_SHADOW_FACES}"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LightingOverrides {
    pub exposure_ev: Option<f32>,
    pub environment: Option<LightingEnvironment>,
    pub view: Option<LightingView>,
}

impl LightingOverrides {
    pub fn is_empty(self) -> bool {
        self.exposure_ev.is_none() && self.environment.is_none() && self.view.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BloomSettings {
    #[serde(default = "light_enabled")]
    pub enabled: bool,
    pub threshold: f32,
    pub intensity: f32,
}

impl BloomSettings {
    pub(super) fn validate(self) -> Result<()> {
        ensure!(
            (0.0..=100.0).contains(&self.threshold) && (0.0..=4.0).contains(&self.intensity),
            "bloom threshold must be in 0..=100 and intensity in 0..=4"
        );
        Ok(())
    }

    pub(super) fn same_authored_value(self, other: Self) -> bool {
        self.enabled == other.enabled
            && self.threshold.to_bits() == other.threshold.to_bits()
            && self.intensity.to_bits() == other.intensity.to_bits()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HdrSettings {
    pub exposure_ev: f32,
    pub environment: LightingEnvironment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment_map: Option<AssetId>,
    #[serde(skip_serializing_if = "unit_intensity")]
    pub environment_intensity: f32,
    pub sun_intensity: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sun_direction: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub local_lights: Vec<LocalLight>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog: Option<FogSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_fog: Option<HeightFogSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_cascades: Option<ShadowCascadeSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bloom: Option<BloomSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_edges: Option<ScreenEdgeSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grade: Option<GradeSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion: Option<AmbientOcclusionSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radiance_cascades: Option<RadianceCascades>,
}

impl Default for HdrSettings {
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            environment: LightingEnvironment::Studio,
            environment_map: None,
            environment_intensity: 1.0,
            sun_intensity: 2.4,
            sun_direction: None,
            local_lights: Vec::new(),
            fog: None,
            height_fog: None,
            shadow_cascades: None,
            bloom: None,
            screen_edges: None,
            grade: None,
            ambient_occlusion: None,
            radiance_cascades: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub(super) struct LightingScene {
    pub(super) asset: AssetId,
    #[serde(flatten)]
    pub(super) settings: HdrSettings,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    boxes: Vec<LightingBox>,
    #[serde(skip_serializing_if = "no_swatch_emission")]
    swatch_emission: [f32; 2],
}

impl<'de> Deserialize<'de> for LightingScene {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Legacy manifests require exposure and sun intensity.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyLighting {
            asset: AssetId,
            exposure_ev: f32,
            sun_intensity: f32,
            #[serde(flatten)]
            settings: HdrSettings,
            #[serde(default)]
            boxes: Vec<LightingBox>,
            #[serde(default)]
            swatch_emission: [f32; 2],
        }

        let legacy = LegacyLighting::deserialize(deserializer)?;
        Ok(Self {
            asset: legacy.asset,
            settings: HdrSettings {
                exposure_ev: legacy.exposure_ev,
                sun_intensity: legacy.sun_intensity,
                ..legacy.settings
            },
            boxes: legacy.boxes,
            swatch_emission: legacy.swatch_emission,
        })
    }
}

fn unit_intensity(value: &f32) -> bool {
    *value == 1.0
}

fn no_swatch_emission(value: &[f32; 2]) -> bool {
    *value == [0.0; 2]
}

impl Scene {
    pub fn hdr(&self) -> Option<&HdrSettings> {
        self.hdr.as_deref()
    }

    pub fn supports_entity_hdr(&self) -> bool {
        self.entities().is_some()
    }

    pub fn supports_scene_hdr(&self) -> bool {
        self.can_configure_hdr()
            && (self.supports_entity_hdr() || !self.has_runtime_ui())
            && self.visibility_materials() != Some(false)
    }

    pub(super) fn can_configure_hdr(&self) -> bool {
        matches!(
            self.geometry,
            Geometry::Entities(_)
                | Geometry::Hybrid(_)
                | Geometry::Skinned(_)
                | Geometry::MeshVisibility(_)
        )
    }

    pub(super) fn validate_scene_hdr_compatibility(&self) -> Result<()> {
        ensure!(
            self.can_configure_hdr(),
            "HDR requires an entity, hybrid, skinned or indexed mesh scene"
        );
        if !self.supports_entity_hdr() {
            ensure!(
                !self.has_runtime_ui(),
                "runtime UI in HDR requires an authored entity scene"
            );
        }
        ensure!(
            self.visibility_materials() != Some(false),
            "indexed HDR requires cooked materials"
        );
        Ok(())
    }

    pub(super) fn lighting_settings(&self) -> Option<&HdrSettings> {
        match &self.geometry {
            Geometry::HdrLighting(definition) => Some(&definition.settings),
            _ => self.hdr(),
        }
    }

    pub(super) fn lighting_settings_mut(&mut self) -> Option<&mut HdrSettings> {
        match &mut self.geometry {
            Geometry::HdrLighting(definition) => Some(&mut definition.settings),
            _ => self.hdr.as_deref_mut(),
        }
    }

    pub fn is_lighting(&self) -> bool {
        self.lighting_settings().is_some()
    }

    pub fn environment_asset(&self) -> Option<&AssetId> {
        self.lighting_settings()?.environment_map.as_ref()
    }

    pub fn local_lights(&self) -> Option<&[LocalLight]> {
        Some(&self.lighting_settings()?.local_lights)
    }

    pub fn fog(&self) -> Option<FogSettings> {
        self.lighting_settings()?.fog
    }

    pub fn height_fog(&self) -> Option<HeightFogSettings> {
        self.lighting_settings()?.height_fog
    }

    pub fn shadow_cascades(&self) -> Option<ShadowCascadeSettings> {
        self.lighting_settings()?.shadow_cascades
    }

    pub fn bloom(&self) -> Option<BloomSettings> {
        self.lighting_settings()?.bloom
    }

    pub fn screen_edges(&self) -> Option<ScreenEdgeSettings> {
        self.lighting_settings()?.screen_edges
    }

    pub fn grade(&self) -> Option<GradeSettings> {
        self.lighting_settings()?.grade
    }

    pub fn ambient_occlusion(&self) -> Option<AmbientOcclusionSettings> {
        self.lighting_settings()?.ambient_occlusion
    }
}

impl HdrSettings {
    fn validate_sun(&self) -> Result<()> {
        ensure!(
            (0.0..=4.0).contains(&self.environment_intensity),
            "environment intensity must be in 0..=4"
        );
        ensure!(
            valid_exposure(self.exposure_ev) && (0.0..=100.0).contains(&self.sun_intensity),
            "lighting exposure or directional intensity is outside the supported range"
        );
        ensure!(
            self.sun_direction.is_none_or(|direction| {
                let length = Vec3::from_array(direction).length_squared();
                length.is_finite() && length >= 1e-8
            }),
            "sun direction must be a finite nonzero vector"
        );
        if let Some(shadows) = self.shadow_cascades {
            shadows.validate()?;
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.environment_map
                .as_ref()
                .is_none_or(|id| id.as_str().starts_with("environment/")),
            "HDR environment asset ID must start with environment/"
        );
        self.validate_sun()?;
        validate_local_lights(&self.local_lights)?;
        if let Some(fog) = self.fog {
            fog.validate()?;
        }
        if let Some(fog) = self.height_fog {
            fog.validate()?;
        }
        if let Some(bloom) = self.bloom {
            bloom.validate()?;
        }
        if let Some(edges) = self.screen_edges {
            edges.validate()?;
        }
        if let Some(grade) = self.grade {
            grade.validate()?;
        }
        if let Some(ao) = self.ambient_occlusion {
            ao.validate()?;
        }
        if let Some(radiance) = self.radiance_cascades {
            radiance_3d::validate_rays(radiance.rays_per_receiver)?;
        }
        Ok(())
    }
}

impl LightingScene {
    pub(super) fn validate(&self) -> Result<()> {
        self.settings.validate()?;
        ensure!(
            self.boxes.len() <= 16,
            "lighting scenes support at most 16 boxes"
        );
        for block in &self.boxes {
            block.validate()?;
        }
        ensure!(
            self.swatch_emission
                .iter()
                .all(|value| (0.0..=32.0).contains(value)),
            "HDR swatch emission must be in 0..=32"
        );
        Ok(())
    }
}

pub(super) struct PreparedLighting {
    pub(crate) vertices: Vec<LightingVertex>,
    pub(crate) material_mesh: LightingMesh,
    radiance_3d: Option<Arc<radiance_3d::Plan>>,
    radiance_settings: Option<RadianceCascades>,
    radiance_cache: Option<radiance::Cache>,
    geometry_shadow: Option<GeometryShadow>,
    exposure_ev: f32,
    environment: probe::PreparedEnvironment,
    environment_intensity: f32,
    view: LightingView,
    sun_intensity: f32,
    sun_direction: Option<Vec3>,
    local_lights: PreparedLocalLights,
    effects: SceneEffects,
    shadow_cascades: Option<ShadowCascades>,
    runtime_effects: RuntimeEffects,
}

#[derive(Default, PartialEq, Eq)]
struct RuntimeEffects {
    occlusion: crate::settings::SceneEffect,
    fog: crate::settings::SceneEffect,
    bloom: crate::settings::SceneEffect,
    shadows: crate::settings::SceneEffect,
}

struct GeometryShadow {
    settings: Option<ShadowCascadeSettings>,
    bounds: CasterBounds,
    indexed_flat_bounds: Option<[Vec3; 2]>,
}

impl PreparedLighting {
    pub(super) fn new(project: &Project, scene: &LightingScene, style: ViewStyle) -> Result<Self> {
        let mesh_index = *project
            .mesh_ids
            .get(&scene.asset)
            .context("missing lighting mesh")?;
        let mut vertices = Vec::new();
        floor(&mut vertices);
        for block in &scene.boxes {
            block.append(&mut vertices);
        }
        sphere(
            &mut vertices,
            [-1.52, -0.35, 0.60],
            0.70,
            [0.83, 0.46, 0.20, 0.96],
            0.18,
            scene.swatch_emission[0],
        );
        sphere(
            &mut vertices,
            [1.50, -0.43, 0.45],
            0.62,
            [0.20, 0.68, 0.75, 0.06],
            0.62,
            scene.swatch_emission[1],
        );
        let material_mesh = LightingMesh::new(project, mesh_index as usize, &mut vertices)?;
        let mut prepared = Self::from_settings(
            &scene.settings,
            style,
            vertices,
            material_mesh,
            None,
            |_| None,
        );
        if let Some(radiance) = scene.settings.radiance_cascades {
            prepared.radiance_3d =
                radiance.prepare(project, &prepared.vertices, &prepared.material_mesh)?;
        }
        Ok(prepared)
    }

    pub(super) fn for_geometry(
        settings: &HdrSettings,
        style: ViewStyle,
        materials: Vec<crate::material_library::SurfaceMaterial>,
        entity_id: impl Fn(&str) -> Option<EntityId>,
    ) -> Self {
        let mut mesh = LightingMesh::default();
        mesh.materials = materials;
        Self::from_settings(
            settings,
            style,
            Vec::new(),
            mesh,
            Some(GeometryShadow {
                settings: settings.shadow_cascades.filter(|settings| settings.enabled),
                bounds: CasterBounds::default(),
                indexed_flat_bounds: None,
            }),
            entity_id,
        )
    }

    pub(super) fn for_indexed(
        settings: &HdrSettings,
        style: ViewStyle,
        bounds: [Vec3; 2],
        flat: Vec<LightingVertex>,
        entity_id: impl Fn(&str) -> Option<EntityId>,
    ) -> Self {
        let mut lighting = Self::for_geometry(settings, style, Vec::new(), entity_id);
        if let Some(first) = flat.first() {
            let first = Vec3::from_array(first.position);
            let bounds = flat.iter().skip(1).fold([first; 2], |[min, max], vertex| {
                let position = Vec3::from_array(vertex.position);
                [min.min(position), max.max(position)]
            });
            lighting
                .geometry_shadow
                .as_mut()
                .unwrap()
                .indexed_flat_bounds = Some(bounds);
        }
        lighting.vertices = flat;
        lighting.set_indexed_caster_bounds(bounds);
        lighting
    }

    pub(super) fn set_indexed_caster_bounds(&mut self, bounds: [Vec3; 2]) {
        self.set_mixed_indexed_caster_bounds(bounds, self.vertices.len());
    }

    pub(super) fn set_mixed_indexed_caster_bounds(
        &mut self,
        bounds: [Vec3; 2],
        static_count: usize,
    ) {
        let shadow = self.geometry_shadow.as_mut().unwrap();
        shadow.bounds = CasterBounds::new(
            bounds
                .into_iter()
                .chain(shadow.indexed_flat_bounds.into_iter().flatten())
                .chain(
                    self.vertices[static_count..]
                        .iter()
                        .map(|vertex| Vec3::from_array(vertex.position)),
                ),
        );
    }

    fn from_settings(
        settings: &HdrSettings,
        style: ViewStyle,
        vertices: Vec<LightingVertex>,
        material_mesh: LightingMesh,
        geometry_shadow: Option<GeometryShadow>,
        entity_id: impl Fn(&str) -> Option<EntityId>,
    ) -> Self {
        let local_lights = PreparedLocalLights::new(&settings.local_lights, entity_id);
        let shadow_cascades = settings
            .shadow_cascades
            .filter(|settings| settings.enabled && geometry_shadow.is_none())
            .map(|settings| {
                let positions = vertices
                    .iter()
                    .map(|vertex| Vec3::from_array(vertex.position));
                ShadowCascades::new(settings, positions.chain(material_mesh.casters()))
            });
        Self {
            vertices,
            material_mesh,
            radiance_3d: None,
            radiance_settings: settings.radiance_cascades,
            radiance_cache: None,
            exposure_ev: settings.exposure_ev,
            environment: probe::PreparedEnvironment::from_settings(settings),
            environment_intensity: settings.environment_intensity,
            geometry_shadow,
            view: if style == ViewStyle::WorldNormals {
                LightingView::Normals
            } else {
                LightingView::Lit
            },
            sun_intensity: settings.sun_intensity,
            sun_direction: settings
                .sun_direction
                .map(|v| Vec3::from_array(v).normalize()),
            local_lights,
            runtime_effects: RuntimeEffects::default(),
            shadow_cascades,
            effects: SceneEffects::from_settings(settings),
        }
    }

    pub(super) fn set_effect_preview(
        &mut self,
        authored: SceneEffects,
        draft: SceneEffects,
    ) -> bool {
        let next = draft.validated_or(authored);
        if self.effects == next {
            return false;
        }
        self.effects = next;
        true
    }

    pub(super) fn prepare_environment(&mut self, project: &Project) -> Result<()> {
        self.environment.prepare(project)
    }

    pub(super) fn environment_asset(&self) -> Option<&AssetId> {
        self.environment.asset()
    }

    pub(super) fn configure(&mut self, settings: LightingOverrides) -> Result<()> {
        if let Some(exposure) = settings.exposure_ev {
            ensure!(
                valid_exposure(exposure),
                "lighting exposure must be in -8..=8 EV"
            );
            self.exposure_ev = exposure;
        }
        if let Some(environment) = settings.environment {
            self.environment.set_preset(environment);
        }
        if let Some(view) = settings.view {
            self.view = view;
        }
        Ok(())
    }

    pub(super) fn cycle_view(&mut self) {
        self.view = self.view.next();
    }

    pub(super) fn cycle_environment(&mut self) {
        self.environment.cycle();
    }

    pub(super) fn adjust_exposure(&mut self, delta: f32) {
        if delta.is_finite() {
            self.exposure_ev = (self.exposure_ev + delta).clamp(-8.0, 8.0);
        }
    }

    pub(super) fn apply_runtime_effects(
        &mut self,
        settings: crate::settings::ResolvedSettings,
    ) -> bool {
        let effects = RuntimeEffects {
            occlusion: settings.ambient_occlusion.value,
            fog: settings.fog.value,
            bloom: settings.bloom.value,
            shadows: settings.shadows.value,
        };
        if self.runtime_effects == effects {
            return false;
        }
        self.runtime_effects = effects;
        true
    }

    pub(super) fn frame(&self, camera: View, elapsed_seconds: f32) -> LightingFrame<'_> {
        use crate::settings::SceneEffect::Authored;

        let packed = &self.local_lights.packed;
        let shadows = self.runtime_effects.shadows == Authored;
        let mut local_lights = packed.lights;
        if !shadows {
            for light in &mut local_lights[..packed.count as usize] {
                light.cone[2] = 0.0;
            }
        }
        let (environment, mut environment_irradiance) = self.environment.uniforms();
        environment_irradiance[0][3] = self.environment_intensity - 1.0;
        let sun_time = if self.geometry_shadow.is_some() {
            0.0
        } else {
            elapsed_seconds
        };
        let sun = self.sun_direction.unwrap_or_else(|| {
            let (x, z) = (-0.78 + 0.75 * sun_time).sin_cos();
            Vec3::new(x, 1.0, z).normalize()
        });
        let (light_matrix, shadow_cascades) = self
            .shadow_cascades
            .as_ref()
            .and_then(|cascades| cascades.matrices(camera, sun))
            .unwrap_or_else(|| {
                if let Some(shadow) = &self.geometry_shadow {
                    if let Some(settings) = shadow.settings
                        && let Some(matrices) =
                            ShadowCascades::fitted(settings, shadow.bounds).matrices(camera, sun)
                    {
                        return matrices;
                    }
                    return (shadow.bounds.matrix(sun), ShadowCascadeUniform::default());
                }
                let focus = Vec3::new(0.0, -0.55, 0.0);
                let light_view = Mat4::look_at_rh(focus + sun * 10.0, focus, sun_up(sun));
                let light_projection = Mat4::orthographic_rh(-5.0, 5.0, -5.0, 5.0, 24.0, 0.1);
                (
                    light_projection * light_view,
                    ShadowCascadeUniform::default(),
                )
            });
        LightingFrame {
            vertices: &self.vertices,
            environment: None,
            radiance_3d: self.radiance_3d.as_ref(),
            material_decals: None,
            uniforms: LightingUniforms {
                camera_matrix: camera.clip.to_cols_array_2d(),
                light_matrix: light_matrix.to_cols_array_2d(),
                eye: camera
                    .eye
                    .extend(if camera.orthographic { 1.0 } else { 0.0 })
                    .to_array(),
                sun: sun.extend(self.sun_intensity).to_array(),
                settings: [self.exposure_ev, environment, self.view.code(), 0.0],
                local_light_count: [packed.count, u32::from(!shadows), 0, 0],
                local_lights,
                fog: self
                    .effects
                    .fog
                    .filter(|fog| {
                        fog.enabled && fog.strength > 0.0 && self.runtime_effects.fog == Authored
                    })
                    .map(|fog| fog.uniform(camera))
                    .unwrap_or_default(),
                bloom: self
                    .effects
                    .bloom
                    .filter(|bloom| bloom.enabled && self.runtime_effects.bloom == Authored)
                    .map_or([0.0; 4], |bloom| {
                        [bloom.threshold, bloom.intensity, 0.0, 0.0]
                    }),
                grade: self
                    .effects
                    .grade
                    .map(GradeSettings::uniform)
                    .unwrap_or_default(),
                ao: AoUniform {
                    settings: self
                        .effects
                        .ambient_occlusion
                        .filter(|ao| ao.enabled && self.runtime_effects.occlusion == Authored)
                        .map_or([0.0; 4], |ao| {
                            [
                                ao.radius,
                                ao.intensity,
                                f32::from(u8::from(ao.multi_bounce)),
                                0.0,
                            ]
                        }),
                },
                view_depth: camera.view_depth.to_array(),
                height_fog: self
                    .effects
                    .height_fog
                    .filter(|fog| {
                        fog.enabled && fog.density > 0.0 && self.runtime_effects.fog == Authored
                    })
                    .map(HeightFogSettings::uniform)
                    .unwrap_or_default(),
                shadow_cascades,
                local_shadows: if shadows {
                    packed.shadows
                } else {
                    Default::default()
                },
                sky_matrix: [[0.0; 4]; 4],
                environment_irradiance,
                grade_ranges: self
                    .effects
                    .grade
                    .filter(|grade| grade.enabled)
                    .map(|g| g.balance.ranges())
                    .unwrap_or_default(),
                screen_edges: self
                    .effects
                    .screen_edges
                    .filter(|edges| edges.enabled)
                    .map(ScreenEdgeSettings::uniform)
                    .unwrap_or_default(),
            },
        }
    }

    pub(super) fn update_attached_lights(&mut self, runtime: &Runtime) {
        self.local_lights.update_attachments(runtime);
    }

    pub(super) fn prepare_mesh(&mut self, camera: View) {
        self.material_mesh.sort_blends(camera);
        if let Some(shadow) = &mut self.geometry_shadow {
            let flat = self
                .vertices
                .iter()
                .map(|vertex| Vec3::from_array(vertex.position));
            shadow.bounds = CasterBounds::new(flat.chain(self.material_mesh.casters()));
        }
    }
}

fn valid_exposure(value: f32) -> bool {
    (-8.0..=8.0).contains(&value)
}

fn sphere(
    vertices: &mut Vec<LightingVertex>,
    center: [f32; 3],
    radius: f32,
    material: [f32; 4],
    roughness: f32,
    emission: f32,
) {
    let center = Vec3::from_array(center);
    vertices.extend(
        crate::materials::SPHERE
            .iter()
            .map(|&normal| LightingVertex {
                position: (center + normal * radius).to_array(),
                normal: normal.to_array(),
                albedo_metallic: material,
                roughness,
                emission,
            }),
    );
}

fn floor(vertices: &mut Vec<LightingVertex>) {
    let mut tile = |x: f32, z: f32, color, metallic: f32| {
        for position in [
            [x, -1.05, z],
            [x, -1.05, z + 0.8],
            [x + 0.8, -1.05, z + 0.8],
            [x, -1.05, z],
            [x + 0.8, -1.05, z + 0.8],
            [x + 0.8, -1.05, z],
        ] {
            let [r, g, b] = color;
            vertices.push(LightingVertex {
                position,
                normal: [0.0, 1.0, 0.0],
                albedo_metallic: [r, g, b, metallic],
                roughness: 0.88,
                emission: 0.0,
            });
        }
    };
    for z in 0..6 {
        for x in 0..8 {
            let color = match (x, z) {
                (0 | 7, _) | (_, 0 | 5) => [0.095, 0.14, 0.19],
                _ if (x + z) % 2 == 0 => [0.28, 0.34, 0.39],
                _ => [0.24, 0.29, 0.34],
            };
            tile(-3.2 + x as f32 * 0.8, -2.4 + z as f32 * 0.8, color, 0.0);
        }
    }
}

#[cfg(test)]
mod tests;
