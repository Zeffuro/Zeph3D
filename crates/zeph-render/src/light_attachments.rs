use anyhow::{Context, Result, ensure};

use crate::{EntityScene, Scene};

impl Scene {
    pub(crate) fn validate_light_attachments(&self) -> Result<()> {
        self.validate_light_attachments_for(self.entities())
    }

    pub(crate) fn validate_light_attachments_for(
        &self,
        entities: Option<&EntityScene>,
    ) -> Result<()> {
        for light in self.local_lights().into_iter().flatten() {
            let Some(id) = &light.attached_to else {
                continue;
            };
            let entities = entities.with_context(|| {
                format!(
                    "local light {:?} can only attach to an authored entity",
                    light.name
                )
            })?;
            ensure!(
                entities.entities.iter().any(|entity| &entity.id == id),
                "local light {:?} references missing entity {id:?} in scene {:?}",
                light.name,
                self.id,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::{
        Project,
        editing::{EditCommand, EditSession},
    };

    use super::*;

    fn manifest() -> Value {
        json!({
            "version": 1,
            "title": "Light Rig",
            "default_scene": "rig",
            "scenes": [{
                "id": "rig",
                "title": "Light Rig",
                "background": [0.02, 0.02, 0.02],
                "hdr": {
                    "local_lights": [{
                        "name": "Fill",
                        "attached_to": "anchor",
                        "position": [0.0, 0.0, 0.0],
                        "color": [1.0, 1.0, 1.0],
                        "intensity": 2.0,
                        "range": 8.0
                    }]
                },
                "geometry": {
                    "type": "entities",
                    "entities": [
                        {"id": "rig", "name": "Rig"},
                        {"id": "anchor", "name": "Anchor", "parent": "rig"},
                        {"id": "cube", "name": "Cube", "visual": {"type": "cube"}}
                    ]
                }
            }]
        })
    }

    #[test]
    fn attachment_validation_runs_after_loading_all_scene_entities() -> Result<()> {
        let mut data = manifest();
        let bytes = serde_json::to_vec(&data)?;
        let project = Project::read_manifest(bytes.as_slice())?;
        assert_eq!(
            project.scenes[0].local_lights().unwrap()[0]
                .attached_to
                .as_deref(),
            Some("anchor")
        );
        data["scenes"][0]["hdr"]["local_lights"][0]["attached_to"] = json!("foreign");
        let bytes = serde_json::to_vec(&data)?;
        let error = Project::read_manifest(bytes.as_slice())
            .err()
            .context("dangling light accepted")?;
        assert!(format!("{error:#}").contains("missing entity \"foreign\""));
        Ok(())
    }

    #[test]
    fn deleting_an_anchor_rejects_atomically_until_the_light_is_detached() -> Result<()> {
        let bytes = serde_json::to_vec(&manifest())?;
        let mut edits = EditSession::read_manifest(bytes.as_slice())?;
        let delete = || EditCommand::DeleteEntity {
            scene: "rig".into(),
            entity: "anchor".into(),
        };
        let set_lights = |attached_to| {
            let mut lights = edits.project().scenes[0].local_lights().unwrap().to_vec();
            lights[0].attached_to = attached_to;
            EditCommand::SetLocalLights {
                scene: "rig".into(),
                lights,
            }
        };
        let detach = set_lights(None);
        let invalid = set_lights(Some("foreign".into()));
        let initial_revision = edits.revision();
        let before = edits.project().scenes[0].entities().unwrap().clone();
        assert!(edits.execute(invalid).is_err());
        assert!(edits.execute(delete()).is_err());
        assert_eq!(edits.revision(), initial_revision);
        assert_eq!(edits.project().scenes[0].entities().unwrap(), &before);
        assert!(!edits.can_undo());

        edits.execute(detach)?;
        edits.execute(delete())?;
        assert_eq!(
            edits.project().scenes[0].entities().unwrap().entities.len(),
            2
        );
        edits.execute(EditCommand::Undo {})?;
        edits.execute(EditCommand::Undo {})?;
        assert_eq!(edits.project().scenes[0].entities().unwrap(), &before);
        assert!(edits.execute(delete()).is_err());
        assert!(edits.can_redo());
        Ok(())
    }
}
