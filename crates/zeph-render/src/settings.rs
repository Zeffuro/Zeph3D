use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeph_rhi::{AntiAliasing, Extent, ReflexMode};

mod dlss_model;
mod frame_limit;
mod metadata;
mod nvidia;
mod render_scale;
mod ui_actions;
pub use dlss_model::DlssModel;
pub use frame_limit::FrameLimit;
pub use metadata::*;
pub use nvidia::FrameGeneration;
pub use render_scale::RenderScale;
pub use ui_actions::SettingsUiAction;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VSync {
    #[default]
    On,
    Off,
}

impl VSync {
    pub const ALL: [Self; 2] = [Self::On, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

impl std::str::FromStr for VSync {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            _ => Err("expected on or off"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Windowed,
    Borderless,
}

impl std::str::FromStr for WindowMode {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "windowed" => Ok(Self::Windowed),
            "borderless" => Ok(Self::Borderless),
            _ => Err("expected windowed or borderless"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "ResolutionParts", into = "ResolutionParts")]
pub struct Resolution(Extent);

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ResolutionParts {
    width: u32,
    height: u32,
}

impl Resolution {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        ensure!(
            (1..=4096).contains(&width) && (1..=4096).contains(&height),
            "resolution must be 1..=4096 pixels per side"
        );
        Ok(Self(Extent { width, height }))
    }

    pub fn extent(self) -> Extent {
        self.0
    }
}

impl TryFrom<ResolutionParts> for Resolution {
    type Error = anyhow::Error;

    fn try_from(parts: ResolutionParts) -> Result<Self> {
        Self::new(parts.width, parts.height)
    }
}

impl From<Resolution> for ResolutionParts {
    fn from(resolution: Resolution) -> Self {
        let Extent { width, height } = resolution.extent();
        Self { width, height }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneEffect {
    #[default]
    Authored,
    Off,
}

impl std::str::FromStr for SceneEffect {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "authored" => Ok(Self::Authored),
            "off" => Ok(Self::Off),
            _ => Err("expected authored or off"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FoliageDensityMode {
    #[default]
    Authored,
    Full,
}

impl FoliageDensityMode {
    pub fn uses_distance_filter(self) -> bool {
        self == Self::Authored
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Authored => "Authored",
            Self::Full => "Full",
        }
    }
}

impl std::str::FromStr for FoliageDensityMode {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "authored" => Ok(Self::Authored),
            "full" => Ok(Self::Full),
            _ => Err("expected authored or full"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Upscaling {
    #[default]
    Off,
    DlssQuality,
    DlssBalanced,
    DlssPerformance,
    FsrQuality,
    XessQuality,
    XessBalanced,
    XessPerformance,
}

impl Upscaling {
    pub const DLSS: [Self; 3] = [Self::DlssQuality, Self::DlssBalanced, Self::DlssPerformance];

    pub const fn is_dlss(self) -> bool {
        matches!(
            self,
            Self::DlssQuality | Self::DlssBalanced | Self::DlssPerformance
        )
    }

    pub const XESS: [Self; 3] = [Self::XessQuality, Self::XessBalanced, Self::XessPerformance];

    pub const fn is_xess(self) -> bool {
        matches!(
            self,
            Self::XessQuality | Self::XessBalanced | Self::XessPerformance
        )
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::DlssQuality => "dlss-quality",
            Self::DlssBalanced => "dlss-balanced",
            Self::DlssPerformance => "dlss-performance",
            Self::FsrQuality => "fsr-quality",
            Self::XessQuality => "xess-quality",
            Self::XessBalanced => "xess-balanced",
            Self::XessPerformance => "xess-performance",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::DlssQuality => "DLSS Quality",
            Self::DlssBalanced => "DLSS Balanced",
            Self::DlssPerformance => "DLSS Performance",
            Self::FsrQuality => "FSR Quality",
            Self::XessQuality => "XeSS Quality",
            Self::XessBalanced => "XeSS Balanced",
            Self::XessPerformance => "XeSS Performance",
        }
    }
}

impl std::str::FromStr for Upscaling {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "dlss-quality" => Ok(Self::DlssQuality),
            "dlss-balanced" => Ok(Self::DlssBalanced),
            "dlss-performance" => Ok(Self::DlssPerformance),
            "fsr-quality" => Ok(Self::FsrQuality),
            "xess-quality" => Ok(Self::XessQuality),
            "xess-balanced" => Ok(Self::XessBalanced),
            "xess-performance" => Ok(Self::XessPerformance),
            _ => Err(
                "expected off, fsr-quality, or a dlss-/xess- quality, balanced or performance mode",
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_mode: Option<WindowMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_aa",
        deserialize_with = "deserialize_aa"
    )]
    pub anti_aliasing: Option<AntiAliasing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion: Option<SceneEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog: Option<SceneEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bloom: Option<SceneEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadows: Option<SceneEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foliage_density: Option<FoliageDensityMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upscaling: Option<Upscaling>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dlss_model: Option<DlssModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_scale: Option<RenderScale>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "nvidia::serialize_reflex",
        deserialize_with = "nvidia::deserialize_reflex"
    )]
    pub reflex: Option<ReflexMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_generation: Option<FrameGeneration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_limit: Option<FrameLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vsync: Option<VSync>,
}

impl SettingsPatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn highest_graphics(self) -> Self {
        Self {
            anti_aliasing: Some(AntiAliasing::Msaa4x),
            ambient_occlusion: Some(SceneEffect::Authored),
            fog: Some(SceneEffect::Authored),
            bloom: Some(SceneEffect::Authored),
            shadows: Some(SceneEffect::Authored),
            foliage_density: Some(FoliageDensityMode::Full),
            upscaling: Some(Upscaling::Off),
            frame_generation: Some(FrameGeneration::Off),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsPreset {
    #[default]
    Project,
    EngineDefaults,
    Highest,
}

impl GraphicsPreset {
    pub const ALL: [Self; 3] = [Self::Project, Self::EngineDefaults, Self::Highest];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Project => "Project settings",
            Self::EngineDefaults => "Engine / Scene defaults",
            Self::Highest => "Highest",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::EngineDefaults => "engine-defaults",
            Self::Highest => "highest",
        }
    }
}

fn serialize_aa<S: Serializer>(
    value: &Option<AntiAliasing>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value.map(AntiAliasing::as_str).serialize(serializer)
}

fn deserialize_aa<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AntiAliasing>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|value| value.parse().map_err(serde::de::Error::custom))
        .transpose()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSource {
    Engine,
    Project,
    Profile,
    User,
    Session,
    Preview,
    Launch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sourced<T> {
    pub value: T,
    pub source: SettingsSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedSettings {
    pub window_mode: Sourced<WindowMode>,
    pub resolution: Sourced<Option<Resolution>>,
    pub anti_aliasing: Sourced<AntiAliasing>,
    pub ambient_occlusion: Sourced<SceneEffect>,
    pub fog: Sourced<SceneEffect>,
    pub bloom: Sourced<SceneEffect>,
    pub shadows: Sourced<SceneEffect>,
    pub foliage_density: Sourced<FoliageDensityMode>,
    pub upscaling: Sourced<Upscaling>,
    pub dlss_model: Sourced<DlssModel>,
    pub render_scale: Sourced<RenderScale>,
    pub reflex: Sourced<ReflexMode>,
    pub frame_generation: Sourced<FrameGeneration>,
    pub frame_limit: Sourced<FrameLimit>,
    pub vsync: Sourced<VSync>,
}

#[derive(Clone, Copy, Default)]
pub struct SettingsLayers<'a> {
    pub project: Option<&'a SettingsPatch>,
    pub profile: Option<&'a SettingsPatch>,
    pub user: Option<&'a SettingsPatch>,
    pub session: Option<&'a SettingsPatch>,
    pub preview: Option<&'a SettingsPatch>,
    pub launch: Option<&'a SettingsPatch>,
}

impl SettingsLayers<'_> {
    fn resolve<T>(self, default: T, select: impl Fn(&SettingsPatch) -> Option<T>) -> Sourced<T> {
        let layers = [
            (SettingsSource::Launch, self.launch),
            (SettingsSource::Preview, self.preview),
            (SettingsSource::Session, self.session),
            (SettingsSource::User, self.user),
            (SettingsSource::Profile, self.profile),
            (SettingsSource::Project, self.project),
        ];
        layers
            .into_iter()
            .find_map(|(source, layer)| {
                layer
                    .and_then(&select)
                    .map(|value| Sourced { source, value })
            })
            .unwrap_or(Sourced {
                source: SettingsSource::Engine,
                value: default,
            })
    }

    pub fn effective(self) -> ResolvedSettings {
        ResolvedSettings {
            window_mode: self.resolve(WindowMode::default(), |layer| layer.window_mode),
            resolution: self.resolve(None, |layer| layer.resolution.map(Some)),
            anti_aliasing: self.resolve(AntiAliasing::default(), |layer| layer.anti_aliasing),
            ambient_occlusion: self
                .resolve(SceneEffect::default(), |layer| layer.ambient_occlusion),
            fog: self.resolve(SceneEffect::default(), |layer| layer.fog),
            bloom: self.resolve(SceneEffect::default(), |layer| layer.bloom),
            shadows: self.resolve(SceneEffect::default(), |layer| layer.shadows),
            foliage_density: self
                .resolve(FoliageDensityMode::default(), |layer| layer.foliage_density),
            upscaling: self.resolve(Upscaling::default(), |layer| layer.upscaling),
            dlss_model: self.resolve(DlssModel::Auto, |layer| layer.dlss_model),
            render_scale: self.resolve(RenderScale::RECOMMENDED, |layer| layer.render_scale),
            reflex: self.resolve(ReflexMode::default(), |layer| layer.reflex),
            frame_generation: self
                .resolve(FrameGeneration::default(), |layer| layer.frame_generation),
            frame_limit: self.resolve(FrameLimit::default(), |layer| layer.frame_limit),
            vsync: self.resolve(VSync::default(), |layer| layer.vsync),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_resolve_in_order_without_mutating_the_user_patch() -> Result<()> {
        let project = SettingsPatch {
            resolution: Some(Resolution::new(1920, 1080)?),
            anti_aliasing: Some(AntiAliasing::Msaa4x),
            ..SettingsPatch::default()
        };
        let profile = SettingsPatch {
            anti_aliasing: Some(AntiAliasing::Fxaa),
            ..SettingsPatch::default()
        };
        let user = SettingsPatch {
            anti_aliasing: Some(AntiAliasing::Taa),
            ..SettingsPatch::default()
        };
        let session = SettingsPatch {
            anti_aliasing: Some(AntiAliasing::Off),
            ..SettingsPatch::default()
        };
        let preview = SettingsPatch {
            anti_aliasing: Some(AntiAliasing::Fxaa),
            ..SettingsPatch::default()
        };
        let launch = SettingsPatch {
            anti_aliasing: Some(AntiAliasing::Msaa4x),
            ..SettingsPatch::default()
        };
        let mut layers = SettingsLayers {
            project: Some(&project),
            profile: Some(&profile),
            user: Some(&user),
            session: Some(&session),
            preview: Some(&preview),
            launch: Some(&launch),
        };
        for (source, value, remove) in [
            (SettingsSource::Launch, AntiAliasing::Msaa4x, 0),
            (SettingsSource::Preview, AntiAliasing::Fxaa, 1),
            (SettingsSource::Session, AntiAliasing::Off, 2),
            (SettingsSource::User, AntiAliasing::Taa, 3),
            (SettingsSource::Profile, AntiAliasing::Fxaa, 4),
            (SettingsSource::Project, AntiAliasing::Msaa4x, 5),
        ] {
            assert_eq!(layers.effective().anti_aliasing, Sourced { value, source });
            let fields = [
                &mut layers.launch,
                &mut layers.preview,
                &mut layers.session,
                &mut layers.user,
                &mut layers.profile,
                &mut layers.project,
            ];
            *fields.into_iter().nth(remove).unwrap() = None;
        }
        assert_eq!(
            layers.effective().anti_aliasing.source,
            SettingsSource::Engine
        );
        assert_eq!(user.anti_aliasing, Some(AntiAliasing::Taa));
        Ok(())
    }

    #[test]
    fn serialized_settings_use_stable_strings_and_reject_invalid_values() -> Result<()> {
        let source = r#"{"window_mode":"borderless","anti_aliasing":"taa","fog":"off","foliage_density":"full","upscaling":"dlss_quality","reflex":"boost","frame_generation":"on","frame_limit":"144","vsync":"off"}"#;
        let patch: SettingsPatch = serde_json::from_str(source)?;
        assert_eq!(serde_json::to_string(&patch)?, source);
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"anti_aliasing":"msaa8x"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"foliage_density":"low"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"upscaling":"dlss"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"reflex":"turbo"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"frame_generation":true}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"frame_limit":"0"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"vsync":"adaptive"}"#).is_err());
        assert!(
            serde_json::from_str::<SettingsPatch>(r#"{"resolution":{"width":0,"height":1080}}"#)
                .is_err()
        );
        Ok(())
    }
}
