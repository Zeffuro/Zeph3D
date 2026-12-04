use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use super::{Entity, EntityScene};
use crate::components::BoneTrigger3d;

pub(crate) fn bone_trigger_asset<'a>(
    entity: &Entity,
    parent: Option<&'a Entity>,
) -> Result<&'a AssetId> {
    ensure!(
        entity.visual.is_none()
            && entity.components.shared_visual_override().is_none()
            && entity.components.shared_visual_source().is_none(),
        "Bone Trigger 3D on {:?} needs an empty entity",
        entity.id
    );
    parent.filter(|parent| {
        parent.components.shared_visual_override().is_none()
            && parent.components.shared_visual_source().is_none()
    }).and_then(Entity::skin_id).with_context(|| {
        format!(
            "Bone Trigger 3D on {:?} needs a direct skinned parent. Remove the component before changing its parent or removing the parent's skin",
            entity.id
        )
    })
}

impl EntityScene {
    pub(crate) fn bone_triggers_3d(&self) -> impl Iterator<Item = (&str, &BoneTrigger3d)> {
        self.entities
            .iter()
            .filter_map(|entity| Some((entity.id.as_str(), entity.components.bone_trigger_3d()?)))
    }

    pub(super) fn validate_bone_trigger_parent(
        &self,
        index: usize,
        parent: Option<usize>,
    ) -> Result<()> {
        let entity = &self.entities[index];
        bone_trigger_asset(entity, parent.map(|parent| &self.entities[parent]))?;
        ensure!(
            self.character.as_ref().is_none_or(|character| {
                character.actor != entity.id
                    && character
                        .colliders
                        .iter()
                        .all(|collider| collider.entity != entity.id)
            }),
            "Bone Trigger 3D on {:?} cannot share a Character Controller actor or scene collider",
            entity.id
        );
        Ok(())
    }
}
