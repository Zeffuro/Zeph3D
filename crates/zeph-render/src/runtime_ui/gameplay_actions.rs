use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::{RuntimeUi, UiButtonAction};
use crate::{GameplayValue, GameplayValueAction, Scene};

const PREFIX: &str = "gameplay/";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplayUiAction {
    pub variable: String,
    pub action: GameplayValueAction,
}

pub(super) fn validate(
    actions: &BTreeMap<String, GameplayUiAction>,
    values: &BTreeMap<String, GameplayValue>,
) -> Result<()> {
    if actions.is_empty() {
        return Ok(());
    }
    ensure!(
        actions.len() <= 32,
        "a scene supports up to 32 gameplay actions"
    );
    for (id, binding) in actions {
        let name = id.strip_prefix(PREFIX).unwrap_or_default();
        ensure!(
            zeph_gameplay::valid_gameplay_name(name.as_bytes()),
            "gameplay action {id} needs a lowercase name under {PREFIX}"
        );
        let value = values.get(&binding.variable).with_context(|| {
            format!(
                "action {id} references undeclared variable {:?}",
                binding.variable
            )
        })?;
        ensure!(
            binding.action.valid_for(value),
            "action {id} needs a valid {} value for {:?}",
            value.type_label(),
            binding.variable
        );
    }
    Ok(())
}

pub(crate) fn is_gameplay_action(id: &AssetId) -> bool {
    id.as_str().starts_with(PREFIX)
}

impl Scene {
    pub fn gameplay_ui_actions(&self) -> impl Iterator<Item = (&str, &GameplayUiAction)> {
        self.effective_runtime_ui()
            .into_iter()
            .flat_map(|ui| ui.gameplay_actions.iter())
            .map(|(id, action)| (id.as_str(), action))
    }
}

impl RuntimeUi {
    pub(crate) fn dispatch_gameplay_actions(
        &mut self,
        runtime: &mut zeph_scene::Runtime,
    ) -> Result<bool> {
        if self.gameplay_actions.is_empty() && !self.ui_button_actions {
            return Ok(false);
        }
        let mut changed = false;
        for (_, id) in self.menu.drain_host_actions_matching(|id| {
            is_gameplay_action(id) || UiButtonAction::from_id(id.as_str()).is_some()
        }) {
            if let Some(action) = UiButtonAction::from_id(id.as_str()) {
                changed |= action.dispatch(runtime)?;
                continue;
            }
            let binding = self
                .gameplay_actions
                .get(id.as_str())
                .with_context(|| format!("unknown gameplay action {id}"))?;
            runtime
                .apply_gameplay_action(&binding.variable, &binding.action)
                .with_context(|| format!("activate gameplay action {id}"))?;
            changed = true;
        }
        Ok(changed)
    }
}
