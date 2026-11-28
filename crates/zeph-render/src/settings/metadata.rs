use zeph_rhi::AntiAliasing;

use super::{ResolvedSettings, Upscaling};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingId {
    WindowMode,
    Resolution,
    AntiAliasing,
    AmbientOcclusion,
    Fog,
    Bloom,
    Shadows,
    FoliageDensity,
    Upscaling,
    RenderScale,
    DlssModel,
    Reflex,
    FrameGeneration,
    FrameLimit,
    VSync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Display,
    Graphics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyPolicy {
    ConfirmDisplayChange,
    RecreateRenderer,
    Live,
}

#[derive(Clone, Copy)]
pub struct Metadata {
    pub id: SettingId,
    pub key: &'static str,
    pub category: Category,
    pub label: &'static str,
    pub help: &'static str,
    pub apply: ApplyPolicy,
}

impl SettingId {
    pub const ALL: [Self; 15] = [
        Self::WindowMode,
        Self::Resolution,
        Self::AntiAliasing,
        Self::AmbientOcclusion,
        Self::Fog,
        Self::Bloom,
        Self::Shadows,
        Self::FoliageDensity,
        Self::Upscaling,
        Self::RenderScale,
        Self::DlssModel,
        Self::Reflex,
        Self::FrameGeneration,
        Self::FrameLimit,
        Self::VSync,
    ];

    pub const fn metadata(self) -> Metadata {
        use ApplyPolicy::*;
        use Category::*;
        let (key, category, label, help, apply) = match self {
            Self::WindowMode => (
                "window_mode",
                Display,
                "Window mode",
                "Run in a resizable window or fill the current monitor without a border.",
                ConfirmDisplayChange,
            ),
            Self::Resolution => (
                "resolution",
                Display,
                "Startup resolution",
                "Set the window or benchmark dimensions in pixels. Borderless uses the monitor size.",
                ConfirmDisplayChange,
            ),
            Self::AntiAliasing => (
                "anti_aliasing",
                Graphics,
                "Anti-aliasing",
                "Smooth edges. Temporal AA requires wgpu and eligible scene geometry.",
                RecreateRenderer,
            ),
            Self::AmbientOcclusion => (
                "ambient_occlusion",
                Graphics,
                "Ambient occlusion",
                "Use the scene's screen-space contact shading when available.",
                Live,
            ),
            Self::Fog => (
                "fog",
                Graphics,
                "Fog",
                "Use authored distance and height fog when available.",
                Live,
            ),
            Self::Bloom => (
                "bloom",
                Graphics,
                "Bloom",
                "Use the scene's glow around bright areas when available.",
                Live,
            ),
            Self::Shadows => (
                "shadows",
                Graphics,
                "Shadows",
                "Use the scene's directional and local shadows or disable them.",
                Live,
            ),
            Self::FoliageDensity => (
                "foliage_density",
                Graphics,
                "Foliage density",
                "Use authored distance limits for tagged plants or show full density.",
                Live,
            ),
            Self::Upscaling => (
                "upscaling",
                Graphics,
                "Upscaling",
                "Choose an upscaler for perspective HDR scenes. FSR and XeSS require Windows Direct3D 12.",
                RecreateRenderer,
            ),
            Self::RenderScale => (
                "render_scale",
                Graphics,
                "Render scale",
                "DLSS or XeSS input size as a percentage of output. The SDK may adjust it to supported dimensions.",
                RecreateRenderer,
            ),
            Self::DlssModel => (
                "dlss_model",
                Graphics,
                "DLSS model",
                "Use the SDK's recommended model or request a fixed NVIDIA preset.",
                RecreateRenderer,
            ),
            Self::Reflex => (
                "reflex",
                Graphics,
                "NVIDIA Reflex",
                "Reduce input latency at native resolution or with an upscaler.",
                RecreateRenderer,
            ),
            Self::FrameGeneration => (
                "frame_generation",
                Graphics,
                "Frame Generation",
                "Insert an extra frame between rendered frames. Pauses for menus and during resize.",
                RecreateRenderer,
            ),
            Self::FrameLimit => (
                "frame_limit",
                Graphics,
                "Frame limit",
                "Cap rendered frames per second. Frame Generation can add display frames.",
                Live,
            ),
            Self::VSync => (
                "vsync",
                Graphics,
                "VSync",
                "Synchronize presentation with the display refresh.",
                ConfirmDisplayChange,
            ),
        };
        Metadata {
            id: self,
            key,
            category,
            label,
            help,
            apply,
        }
    }

    pub fn unavailable(
        self,
        settings: &ResolvedSettings,
        caps: Capabilities,
    ) -> Option<&'static str> {
        match self {
            Self::WindowMode if !caps.windowed => Some("Requires a player window."),
            Self::AntiAliasing
                if settings.anti_aliasing.value == AntiAliasing::Taa && !caps.taa =>
            {
                Some("Temporal AA is unavailable for this renderer or scene.")
            }
            Self::AntiAliasing
                if settings.anti_aliasing.value == AntiAliasing::Msaa4x && !caps.msaa4x =>
            {
                Some("4× MSAA is unavailable on this adapter.")
            }
            Self::AmbientOcclusion if !caps.ambient_occlusion => {
                Some("This scene has no authored ambient occlusion.")
            }
            Self::Fog if !caps.fog => Some("This scene has no authored fog."),
            Self::Bloom if !caps.bloom => Some("This scene has no authored bloom."),
            Self::Shadows if !caps.shadows => Some("Requires a scene with HDR lighting."),
            Self::FoliageDensity if !caps.foliage_density => Some("No tagged foliage"),
            Self::Upscaling if settings.upscaling.value.is_dlss() && !caps.dlss => {
                Some("DLSS is unavailable here.")
            }
            Self::Upscaling if settings.upscaling.value == Upscaling::FsrQuality && !caps.fsr => {
                Some("FSR Quality is unavailable here.")
            }
            Self::Upscaling if settings.upscaling.value.is_xess() && !caps.xess => {
                Some("XeSS is unavailable here.")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Capabilities {
    pub windowed: bool,
    pub taa: bool,
    pub msaa4x: bool,
    pub ambient_occlusion: bool,
    pub fog: bool,
    pub bloom: bool,
    pub shadows: bool,
    pub foliage_density: bool,
    pub dlss: bool,
    pub fsr: bool,
    pub xess: bool,
}

impl Capabilities {
    pub fn for_scene(scene: &crate::Scene) -> Self {
        Self {
            ambient_occlusion: scene
                .ambient_occlusion()
                .is_some_and(|effect| effect.enabled),
            fog: scene.fog().is_some_and(|effect| effect.enabled)
                || scene.height_fog().is_some_and(|effect| effect.enabled),
            bloom: scene.bloom().is_some_and(|effect| effect.enabled),
            shadows: scene.is_lighting(),
            foliage_density: scene
                .entities()
                .is_some_and(crate::project_meshes::has_foliage_density),
            dlss: scene.is_lighting(),
            fsr: scene.is_lighting(),
            xess: scene.is_lighting(),
            ..Self::default()
        }
    }
}
