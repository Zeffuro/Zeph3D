use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::UiRoot;
use crate::{GameplayValue, Project, Scene};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeUiMode {
    Inherit,
    Override,
    Disabled,
}

impl RuntimeUiMode {
    pub(crate) fn for_local_root(has_root: bool) -> Self {
        if has_root {
            Self::Override
        } else {
            Self::Inherit
        }
    }
}

impl Scene {
    pub fn runtime_ui_mode(&self) -> RuntimeUiMode {
        self.runtime_ui_mode
            .unwrap_or_else(|| RuntimeUiMode::for_local_root(self.has_runtime_ui_override()))
    }

    pub fn has_runtime_ui_override(&self) -> bool {
        self.runtime_ui.is_some()
    }

    pub(crate) fn effective_runtime_ui(&self) -> Option<&UiRoot> {
        match self.runtime_ui_mode() {
            RuntimeUiMode::Inherit if self.entities().is_some() => {
                self.inherited_runtime_ui.as_deref()
            }
            RuntimeUiMode::Override => self.runtime_ui.as_ref(),
            RuntimeUiMode::Inherit | RuntimeUiMode::Disabled => None,
        }
    }

    pub(crate) fn require_local_runtime_ui(&self) -> Result<&UiRoot> {
        ensure!(
            self.runtime_ui_mode() == RuntimeUiMode::Override,
            "Choose a scene UI override to edit scene bindings"
        );
        self.runtime_ui
            .as_ref()
            .context("This scene has no local Runtime UI")
    }

    pub(crate) fn runtime_ui_bindings(&self) -> impl Iterator<Item = &UiRoot> {
        self.runtime_ui.iter().chain(
            self.effective_runtime_ui()
                .filter(|_| self.runtime_ui_mode() == RuntimeUiMode::Inherit),
        )
    }
}

impl Project {
    pub fn default_runtime_ui_id(&self) -> Option<&AssetId> {
        self.default_runtime_ui.as_ref().map(UiRoot::document)
    }

    pub(crate) fn authored_runtime_ui_roots(&self) -> impl Iterator<Item = &UiRoot> {
        self.default_runtime_ui.iter().chain(
            self.scenes
                .iter()
                .filter_map(|scene| scene.runtime_ui.as_ref()),
        )
    }

    pub(crate) fn refresh_inherited_runtime_ui(&mut self) {
        let inherited = self.default_runtime_ui.clone().map(Arc::new);
        for scene in &mut self.scenes {
            scene.inherited_runtime_ui.clone_from(&inherited);
        }
    }

    pub(crate) fn validate_default_runtime_ui_gameplay(
        &self,
        game_variables: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        if let Some(root) = &self.default_runtime_ui {
            Self::validate_default_root(root, game_variables)?;
            if let Some(document) = self.runtime_ui(root.document()) {
                let values = crate::gameplay_variables::declarations(None, game_variables);
                super::progress::validate(document, &values)
                    .and_then(|()| super::item_lists::validate(document, &values))
                    .context("project Default UI requires game/ variables")?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_default_root(
        root: &UiRoot,
        game_variables: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        root.validate().context("project Default UI")?;
        ensure!(
            root.combat_hud().is_none(),
            "project Default UI cannot use scene-specific combat HUD hooks"
        );
        root.validate_gameplay_bindings(&crate::gameplay_variables::declarations(
            None,
            game_variables,
        ))
        .context("project Default UI requires game/ variables")
    }
}
