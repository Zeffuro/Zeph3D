use std::collections::HashSet;

use anyhow::Result;
use zeph_gameplay::character::CameraPerspective;
use zeph_scene::{DrawInstance, EntityId};

use crate::{EntityScene, picking::AuthoredGeometry};

impl super::SceneRenderer {
    pub fn camera_auto_capture(&self, project: &crate::Project) -> bool {
        self.character.as_ref().is_some_and(|character| {
            let look = character.camera().config().look;
            look.perspective == CameraPerspective::FirstPerson
                && look.auto_capture
                && !character.locks_camera_input()
                && project.scenes[self.scene].play_camera_view().is_none()
        })
    }

    pub fn sample_live_camera(&mut self, elapsed: Option<std::time::Duration>) {
        if let Some(character) = &mut self.character {
            character.set_live_fraction(elapsed.map(|time| {
                let phase = time.as_nanos() * u128::from(zeph_scene::FIXED_HZ);
                (phase % 1_000_000_000) as f32 / 1_000_000_000.0
            }));
        }
    }
}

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
