use anyhow::Result;
use eframe::egui;
use zeph_render::{
    Entity, EntityScene, EntityVisual,
    components::{ComponentValue, VISUAL_YAW_ID},
    editing::{EditCommand, EntityPropertyEdit},
};

pub(in crate::editor) const LABEL: &str = "Turn Model 180°";

pub(in crate::editor) fn show(
    ui: &mut egui::Ui,
    scene_id: &str,
    scene: &EntityScene,
    actor: &str,
) -> Option<Vec<EditCommand>> {
    let model = super::visual_picker::choose(
        ui,
        LABEL,
        "Turn the rendered model by half a turn around its local up axis.",
        "Add or unlock a model on this actor or one of its children.",
        || editable_models(scene, actor),
    )?;
    Some(turn_commands(scene_id, model))
}

fn editable_models<'a>(scene: &'a EntityScene, actor: &str) -> Result<Vec<&'a Entity>> {
    let mut visual_for = scene.visual_resolver();
    let mut models = scene.character_fit_visuals(actor)?;
    models.retain(|model| {
        !scene.editor_state(&model.id).locked
            && visual_for(model).is_some_and(EntityVisual::supports_visual_yaw)
            && model
                .components
                .get(VISUAL_YAW_ID)
                .is_none_or(|record| record.descriptor().is_some())
    });
    Ok(models)
}

fn turn_commands(scene: &str, model: &Entity) -> Vec<EditCommand> {
    let edit = |property| EditCommand::SetEntityProperty {
        scene: scene.to_owned(),
        entities: vec![model.id.clone()],
        property,
    };
    let mut commands = Vec::new();
    if model.components.get(VISUAL_YAW_ID).is_none() {
        commands.push(edit(EntityPropertyEdit::ComponentPresence {
            component: VISUAL_YAW_ID.into(),
            present: true,
        }));
    }
    let yaw = model.components.visual_yaw();
    let reversed = if yaw > 0.0 { yaw - 180.0 } else { yaw + 180.0 };
    commands.push(edit(EntityPropertyEdit::Component {
        component: VISUAL_YAW_ID.into(),
        property: "yaw".to_owned(),
        value: Some(ComponentValue::Number(reversed)),
    }));
    commands
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use zeph_render::editing::EditSession;

    use super::*;

    fn stage(session: &EditSession) -> &EntityScene {
        session.project().scenes[0].entities().unwrap()
    }

    #[test]
    fn turn_model_targets_an_editable_body_and_undoes_in_one_step() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let asset = "assets/anim/textured-signal-arm.zasset";
        fs::create_dir_all(scratch.path().join("assets/anim"))?;
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../projects/showcase")
                .join(asset),
            scratch.path().join(asset),
        )?;
        fs::write(
            scratch.path().join("project.json"),
            br#"{
            "version":1,"title":"Model facing","default_scene":"main","scenes":[{
                "id":"main","title":"Main","background":[0,0,0],"geometry":{
                    "type":"entities","editor_states":{"locked":{"locked":true}},"entities":[
                        {"id":"actor","name":"Actor","transform":{"rotation_degrees":[0,25,0]},
                         "visual":{"type":"skinned","asset":"anim/textured-signal-arm"}},
                        {"id":"body","name":"Body","parent":"actor",
                         "visual":{"type":"skinned","asset":"anim/textured-signal-arm"}},
                        {"id":"locked","name":"Locked","parent":"actor",
                         "visual":{"type":"skinned","asset":"anim/textured-signal-arm"}},
                        {"id":"cube","name":"Cube","parent":"actor","visual":{"type":"cube"}},
                        {"id":"other","name":"Other",
                         "visual":{"type":"skinned","asset":"anim/textured-signal-arm"}}
                    ]
                }
            }]
        }"#,
        )?;
        let mut session = EditSession::load(scratch.path())?;
        let scene = stage(&session);
        let candidates = editable_models(scene, "actor")?;
        assert_eq!(
            candidates
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["actor", "body"]
        );
        let before = scene
            .entities
            .iter()
            .map(|entity| entity.transform)
            .collect::<Vec<_>>();
        let commands = turn_commands("main", candidates[1]);
        assert_eq!(commands.len(), 2);
        session.begin_transaction()?;
        session.preview_transaction(commands)?;
        assert!(session.commit_transaction()?);
        assert_eq!(stage(&session).entities[1].components.visual_yaw(), 180.0);
        assert!(
            stage(&session)
                .entities
                .iter()
                .map(|entity| entity.transform)
                .eq(before)
        );
        assert!(
            stage(&session).entities[0]
                .components
                .get(VISUAL_YAW_ID)
                .is_none()
        );

        session.execute(EditCommand::Undo {})?;
        assert!(
            stage(&session).entities[1]
                .components
                .get(VISUAL_YAW_ID)
                .is_none()
        );
        session.execute(EditCommand::Redo {})?;
        assert_eq!(stage(&session).entities[1].components.visual_yaw(), 180.0);
        let commands = turn_commands("main", &stage(&session).entities[1]);
        let [reverse] = commands.try_into().expect("existing yaw takes one edit");
        session.execute(reverse)?;
        assert_eq!(stage(&session).entities[1].components.visual_yaw(), 0.0);
        Ok(())
    }
}
