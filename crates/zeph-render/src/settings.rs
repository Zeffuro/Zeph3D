use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeph_rhi::{AntiAliasing, Extent};

mod metadata;
pub use metadata::*;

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
    FsrQuality,
}

impl Upscaling {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::DlssQuality => "dlss-quality",
            Self::FsrQuality => "fsr-quality",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::DlssQuality => "DLSS Quality",
            Self::FsrQuality => "FSR Quality",
        }
    }
}

impl std::str::FromStr for Upscaling {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "dlss-quality" => Ok(Self::DlssQuality),
            "fsr-quality" => Ok(Self::FsrQuality),
            _ => Err("expected off, dlss-quality or fsr-quality"),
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
    pub foliage_density: Option<FoliageDensityMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upscaling: Option<Upscaling>,
}

impl SettingsPatch {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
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
    pub foliage_density: Sourced<FoliageDensityMode>,
    pub upscaling: Sourced<Upscaling>,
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
            foliage_density: self
                .resolve(FoliageDensityMode::default(), |layer| layer.foliage_density),
            upscaling: self.resolve(Upscaling::default(), |layer| layer.upscaling),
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
        let source = r#"{"window_mode":"borderless","anti_aliasing":"taa","fog":"off","foliage_density":"full","upscaling":"dlss_quality"}"#;
        let patch: SettingsPatch = serde_json::from_str(source)?;
        assert_eq!(serde_json::to_string(&patch)?, source);
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"anti_aliasing":"msaa8x"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"foliage_density":"low"}"#).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"upscaling":"dlss"}"#).is_err());
        assert!(
            serde_json::from_str::<SettingsPatch>(r#"{"resolution":{"width":0,"height":1080}}"#)
                .is_err()
        );
        Ok(())
    }
}
