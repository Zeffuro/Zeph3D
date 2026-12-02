use super::*;

const GRADE: GradeSettings = GradeSettings {
    enabled: true,
    gain: [2.0, 1.0, 0.0],
    contrast: 1.25,
    saturation: 0.75,
    balance: crate::ColorBalance::NEUTRAL,
};

fn set_grade(grade: Option<GradeSettings>) -> EditCommand {
    EditCommand::SetGrade {
        scene: SCENE.into(),
        grade,
    }
}

#[test]
fn grade_manifest_defaults_and_validates_geometry() -> Result<()> {
    let mut draft = manifest();
    let scenes = &mut draft["scenes"];
    scenes[0]["geometry"]["grade"] = json!({});
    let project = Project::read_manifest(serde_json::to_vec(&draft)?.as_slice())?;
    assert_eq!(project.scenes[0].grade(), Some(GradeSettings::default()));
    assert_eq!(project.scenes[1].grade(), None);

    for grade in [
        json!({"gain": [1.0, 1.0]}),
        json!({"gain": [1.0, 1.0, 2.01]}),
        json!({"contrast": -0.01}),
        json!({"saturation": 2.01, "enabled": false}),
        json!({"balance":{"black_point":0.75,"white_point":0.74}}),
        json!({"balance":{"midtones":[1.01,0.3,0.6]}}),
        json!({"extra": true}),
    ] {
        draft["scenes"][0]["geometry"]["grade"] = grade;
        assert!(Project::read_manifest(serde_json::to_vec(&draft)?.as_slice()).is_err());
    }
    let mut draft = manifest();
    draft["scenes"][1]["geometry"]["grade"] = json!({});
    assert!(Project::read_manifest(serde_json::to_vec(&draft)?.as_slice()).is_err());
    Ok(())
}

#[test]
fn grade_edit_preserves_preview_and_history() -> Result<()> {
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest())?.as_slice())?;
    let initial = session.manifest_json()?;
    let serialized: Value = serde_json::from_slice(&initial)?;
    assert!(serialized["scenes"][0]["geometry"].get("grade").is_none());
    let command = serde_json::from_value::<EditCommand>(json!({
        "command": "set_grade", "scene": SCENE,
        "grade": {"gain": GRADE.gain, "contrast": GRADE.contrast, "saturation": GRADE.saturation}
    }))?;
    let invalid = set_grade(Some(GradeSettings {
        gain: [f32::NAN, 1.0, 1.0],
        ..GRADE
    }));

    session.begin_transaction()?;
    session.preview_transaction([command.clone()])?;
    let preview = session.manifest_json()?;
    assert_eq!(session.project().scenes[0].grade(), Some(GRADE));
    assert!(
        session
            .preview_transaction([set_grade(Some(GradeSettings::default())), invalid.clone()])
            .is_err()
    );
    assert_eq!(session.manifest_json()?, preview);
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, initial);

    session.begin_transaction()?;
    session.preview_transaction([set_grade(Some(GradeSettings::default())), command.clone()])?;
    assert!(session.commit_transaction()?);
    let reopened = EditSession::read_manifest(session.manifest_json()?.as_slice())?;
    assert_eq!(reopened.manifest_json()?, preview);
    assert_eq!(reopened.project().scenes[0].grade(), Some(GRADE));

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(session.execute(invalid).is_err());
    assert!(
        session
            .execute(EditCommand::SetGrade {
                scene: "triangle".into(),
                grade: None,
            })
            .is_err()
    );
    session.execute(set_grade(None))?;
    assert!(!session.is_dirty());
    assert!(!session.can_undo());
    assert!(session.can_redo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, preview);
    let revision = session.revision();
    session.execute(command)?;
    assert_eq!(session.revision(), revision);
    session.execute(set_grade(None))?;
    assert_eq!(session.manifest_json()?, initial);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, preview);
    Ok(())
}

#[test]
fn only_enabled_nonidentity_grade_packs_active_uniforms() -> Result<()> {
    let mut session = EditSession::load(&showcase())?;
    for grade in [
        None,
        Some(GradeSettings::default()),
        Some(GradeSettings {
            enabled: false,
            ..GRADE
        }),
        Some(GRADE),
    ] {
        session.execute(set_grade(grade))?;
        let project = session.project();
        let mut scene = SceneRenderer::new(project, project.scene_index(Some(SCENE))?)?;
        let (uniforms, _, _) = sample(project, &mut scene, 0)?;
        let (gain, contrast_saturation) = if grade == Some(GRADE) {
            ([2.0, 1.0, 0.0, 1.0], [1.25, 0.75, 0.0, 0.0])
        } else {
            ([0.0; 4], [0.0; 4])
        };
        assert_eq!(uniforms.grade.gain, gain);
        assert_eq!(uniforms.grade.contrast_saturation, contrast_saturation);
        scene.configure_lighting(LightingOverrides {
            view: Some(LightingView::Ungraded),
            ..Default::default()
        })?;
        let (ungraded, _, _) = sample(project, &mut scene, 0)?;
        assert_eq!(ungraded.settings[2], 8.0);
    }
    Ok(())
}
