use anyhow::{Result, ensure};
use zeph_asset::AssetId;
use zeph_gameplay::UiWidgetState;
use zeph_scene::Runtime;
use zeph_ui::{Document, Intent, Widget};

use super::{RuntimeUi, valid_script_widget_name};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WidgetUiOperation {
    Show,
    Hide,
    ToggleVisibility,
    Enable,
    Disable,
    ToggleEnabled,
}

impl WidgetUiOperation {
    pub const ALL: [Self; 6] = [
        Self::Show,
        Self::Hide,
        Self::ToggleVisibility,
        Self::Enable,
        Self::Disable,
        Self::ToggleEnabled,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Show => "Show",
            Self::Hide => "Hide",
            Self::ToggleVisibility => "Toggle visibility",
            Self::Enable => "Enable",
            Self::Disable => "Disable",
            Self::ToggleEnabled => "Toggle enabled",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Hide => "hide",
            Self::ToggleVisibility => "toggle-visibility",
            Self::Enable => "enable",
            Self::Disable => "disable",
            Self::ToggleEnabled => "toggle-enabled",
        }
    }

    pub fn action_id(self, target: &str) -> Result<AssetId> {
        ensure!(
            valid_script_widget_name(target),
            "invalid widget name {target:?}"
        );
        Ok(AssetId::parse(format!("widget/{}/{target}", self.id()))?)
    }

    fn update(self, state: &mut UiWidgetState) {
        match self {
            Self::Show => state.visible = true,
            Self::Hide => state.visible = false,
            Self::ToggleVisibility => state.visible = !state.visible,
            Self::Enable => state.enabled = true,
            Self::Disable => state.enabled = false,
            Self::ToggleEnabled => state.enabled = !state.enabled,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiButtonAction<'a> {
    Widget {
        target: &'a str,
        operation: WidgetUiOperation,
    },
    Emit {
        name: &'a str,
    },
}

impl<'a> UiButtonAction<'a> {
    pub fn from_id(id: &'a str) -> Option<Self> {
        if let Some(name) = id.strip_prefix("ui-signal/") {
            return valid_script_widget_name(name).then_some(Self::Emit { name });
        }
        let (action, target) = id.strip_prefix("widget/")?.split_once('/')?;
        let operation = WidgetUiOperation::ALL
            .into_iter()
            .find(|operation| operation.id() == action)?;
        valid_script_widget_name(target).then_some(Self::Widget { target, operation })
    }

    pub fn signal_id(name: &str) -> Result<AssetId> {
        ensure!(
            valid_script_widget_name(name),
            "invalid UI signal name {name:?}"
        );
        Ok(AssetId::parse(format!("ui-signal/{name}"))?)
    }

    pub(super) fn dispatch(self, runtime: &mut Runtime) -> Result<bool> {
        match self {
            Self::Widget { target, operation } => {
                runtime.update_ui_widget(target, |state| operation.update(state))
            }
            Self::Emit { name } => {
                runtime.publish_ui_activation(name)?;
                Ok(false)
            }
        }
    }
}

pub(crate) fn validate_action_lists(document: &Document) -> Result<()> {
    for node in &document.nodes {
        if let Widget::Button {
            intent: Intent::ActionList { actions },
        } = &node.kind
        {
            for id in actions {
                ensure!(
                    UiButtonAction::from_id(id.as_str()).is_some() || super::is_gameplay_action(id),
                    "widget {} action list only accepts widget, gameplay variable and signal actions, found {id}",
                    node.id
                );
            }
        }
    }
    Ok(())
}

impl RuntimeUi {
    pub(crate) fn bind_ui_button_actions(&mut self) -> Result<bool> {
        let mut ids = Vec::new();
        let mut emits_signals = false;
        self.menu.ui().document().visit_host_actions(|_, _, id| {
            if let Some(action) = UiButtonAction::from_id(id.as_str()) {
                emits_signals |= matches!(action, UiButtonAction::Emit { .. });
                ids.push(id.clone());
            }
            Ok(())
        })?;
        self.ui_button_actions = !ids.is_empty()
            || self.menu.ui().document().nodes.iter().any(|node| {
                matches!(
                    node.kind,
                    Widget::Button {
                        intent: Intent::ActionList { .. }
                    }
                )
            });
        self.menu.allow_host_actions(ids);
        Ok(emits_signals)
    }
}

#[cfg(all(test, feature = "luau"))]
mod tests;
