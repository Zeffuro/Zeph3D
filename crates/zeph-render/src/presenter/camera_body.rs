use std::collections::HashSet;

use anyhow::Result;
use zeph_gameplay::character::CameraPerspective;
use zeph_scene::{DrawInstance, EntityId};

use crate::{EntityScene, picking::AuthoredGeometry};

pub(super) fn hidden_entities(
    scene: &EntityScene,
    geometry: &AuthoredGeometry,
) -> Result<Option<HashSet<EntityId>>> {
    let Some(settings) = scene.character.as_ref() else {
        return Ok(None);
    };
    let Some(body) = settings
        .first_person_body
        .as_deref()
        .filter(|_| settings.camera.look.perspective == CameraPerspective::FirstPerson)
    else {
        return Ok(None);
    };
    let authored: HashSet<_> = scene
        .character_branch(body)?
        .map(|entity| entity.id.as_str())
        .collect();
    Ok(Some(
        geometry
            .entities()
            .filter_map(|(entity, id)| authored.contains(id).then_some(entity))
            .collect(),
    ))
}

pub(super) fn visible<'a>(
    instances: &'a [DrawInstance],
    hidden: Option<&'a HashSet<EntityId>>,
) -> impl Iterator<Item = &'a DrawInstance> {
    instances
        .iter()
        .filter(move |instance| hidden.is_none_or(|hidden| !hidden.contains(&instance.entity)))
}

#[cfg(test)]
mod tests;
