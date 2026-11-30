use std::{borrow::Cow, collections::BTreeMap};

use anyhow::{Context, Result, ensure};
use zeph_gameplay::{GameplayCatalog, GameplayValue, qualified_game_variables};

use crate::{EntityScene, Project, Scene, validate_trigger_connections};

static EMPTY: BTreeMap<String, GameplayValue> = BTreeMap::new();

#[cfg(test)]
mod catalog_tests;

pub(crate) fn declarations<'a>(
    scene: Option<&'a EntityScene>,
    game: &'a BTreeMap<String, GameplayValue>,
) -> Cow<'a, BTreeMap<String, GameplayValue>> {
    let scene = scene.map_or(&EMPTY, |entity_scene| &entity_scene.gameplay_values);
    if game.is_empty() {
        return Cow::Borrowed(scene);
    }
    let mut values = scene.clone();
    values.extend(qualified_game_variables(game));
    Cow::Owned(values)
}

impl Project {
    pub fn game_variables(&self) -> &BTreeMap<String, GameplayValue> {
        &self.game_variables
    }

    pub fn gameplay_catalog(&self) -> &GameplayCatalog {
        &self.gameplay_catalog
    }

    pub fn gameplay_variables_for<'a>(
        &'a self,
        scene: Option<&'a EntityScene>,
    ) -> Cow<'a, BTreeMap<String, GameplayValue>> {
        declarations(scene, &self.game_variables)
    }
}

pub(crate) fn validate_scene(scene: &Scene, game: &BTreeMap<String, GameplayValue>) -> Result<()> {
    let entities = scene.entities();
    let values = declarations(entities, game);
    for ui in scene.runtime_ui_bindings() {
        ensure!(
            entities.is_some() || (ui.gameplay_labels.is_empty() && ui.gameplay_actions.is_empty()),
            "runtime UI gameplay bindings require an authored entity scene"
        );
        ui.validate_gameplay_bindings(&values)?;
    }
    validate_triggers(entities, &values)
}

pub(crate) fn validate_triggers(
    scene: Option<&EntityScene>,
    values: &BTreeMap<String, GameplayValue>,
) -> Result<()> {
    if let Some(character) = scene.and_then(|scene| scene.character.as_ref()) {
        for collider in &character.colliders {
            validate_trigger_connections(&collider.connections, values)
                .with_context(|| format!("connections for trigger {:?}", collider.entity))?;
        }
    }
    Ok(())
}
