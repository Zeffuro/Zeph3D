use zeph_ui::Layer;

use super::{Category, SettingId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsUiAction {
    Category(Category),
    Change(SettingId),
    ResetCategory,
    ResetAll,
    Apply,
    Keep,
    Revert,
}

impl SettingsUiAction {
    pub fn from_id(id: &str) -> Option<Self> {
        Some(match id.strip_prefix("settings/")? {
            "display" => Self::Category(Category::Display),
            "graphics" => Self::Category(Category::Graphics),
            "reset_category" => Self::ResetCategory,
            "reset_all" => Self::ResetAll,
            "apply" => Self::Apply,
            "keep" => Self::Keep,
            "revert" => Self::Revert,
            value => {
                let key = value.strip_prefix("change/")?;
                Self::Change(
                    SettingId::ALL
                        .into_iter()
                        .find(|setting| setting.metadata().key == key)?,
                )
            }
        })
    }

    pub const fn layer(self) -> Layer {
        match self {
            Self::Keep | Self::Revert => Layer::Confirm,
            _ => Layer::Settings,
        }
    }
}
