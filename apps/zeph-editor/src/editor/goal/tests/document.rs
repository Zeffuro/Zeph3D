use super::*;

#[test]
fn goal_setup_keeps_existing_hud_files_and_undoes_the_new_document() -> Result<()> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("assets/ui");
    fs::create_dir_all(&directory)?;
    let original = br#"{"schema_version":3,"startup_layer":"hud","nodes":[]}"#;
    let first = directory.join("level-finish-ui.json");
    let second = directory.join("level-finish-ui-2.json");
    fs::write(&first, original)?;
    fs::write(&second, original)?;
    install_goal_test_font(root.path())?;
    let mut editor = parented_goal_editor(root.path())?;
    let before = editor.session.manifest_json()?;
    editor.invoke_action(ADD_GOAL, None)?;
    let setup = editor.goal_setup.take().unwrap();
    let id = AssetId::parse("ui/level-finish-ui-3")?;
    assert_eq!(setup.new_document.as_ref(), Some(&id));
    editor.apply_goal_setup(&setup)?;
    assert_eq!(
        editor.session.project().scenes[0].runtime_ui_id(),
        Some(&id)
    );
    let after = editor.session.manifest_json()?;
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.session.manifest_json()?, after);
    editor.save_project()?;
    drop(editor);
    let project = Project::load_manifest(&root.path().join("project.json"))?;
    assert_eq!(project.scenes[0].runtime_ui_id(), Some(&id));
    assert!(
        project
            .runtime_ui(&id)
            .unwrap()
            .nodes
            .iter()
            .any(is_restart)
    );
    assert_eq!(fs::read(first)?, original);
    assert_eq!(fs::read(second)?, original);
    Ok(())
}

#[test]
fn goal_setup_refuses_a_late_conflict_until_the_author_reviews_the_new_name() -> Result<()> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("assets/ui");
    fs::create_dir_all(&directory)?;
    let mut editor = parented_goal_editor(root.path())?;
    let before = editor.session.manifest_json()?;
    let history = editor.session.undo_history().count();
    editor.invoke_action(ADD_GOAL, None)?;
    let setup = editor.goal_setup.take().unwrap();
    let original = AssetId::parse("ui/level-finish-ui")?;
    assert_eq!(setup.new_document.as_ref(), Some(&original));
    let occupied = directory.join("level-finish-ui.json");
    fs::write(&occupied, b"external edit")?;
    let error = editor.apply_goal_setup(&setup).unwrap_err();
    assert!(format!("{error:#}").contains("already exists on disk"));
    assert_eq!(editor.session.manifest_json()?, before);
    assert_eq!(editor.session.undo_history().count(), history);
    assert!(
        !root
            .path()
            .join("assets/texture/shaped-ui-font.zasset")
            .exists()
    );
    editor.invoke_action(ADD_GOAL, None)?;
    let setup = editor.goal_setup.take().unwrap();
    let next = AssetId::parse("ui/level-finish-ui-2")?;
    assert_eq!(setup.new_document.as_ref(), Some(&next));
    editor.apply_goal_setup(&setup)?;
    assert_eq!(
        editor.session.project().scenes[0].runtime_ui_id(),
        Some(&next)
    );
    assert_eq!(fs::read(occupied)?, b"external edit");
    Ok(())
}

#[test]
fn goal_setup_respects_other_scenes_and_both_sides_of_registered_paths() -> Result<()> {
    let root = tempfile::tempdir()?;
    install_goal_test_font(root.path())?;
    let manifest = root.path().join("project.json");
    let source = json!({
        "version":1,"title":"Goals","default_scene":"level",
        "scenes":[
            {"id":"level","title":"Level","projection":"perspective","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]}},
            {"id":"garden","title":"Garden","projection":"perspective","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]},
             "runtime_ui":{"document":"ui/level-finish-ui","font":"texture/shaped-ui-font","shaped_font":true}}
        ],
        "runtime_ui_overrides":{"ui/level-finish-ui":{
            "schema_version":3,"startup_layer":"hud","nodes":[
                {"id":7,"layer":"hud","kind":{"type":"label"},"text":"Garden only"}
            ]
        }}
    });
    fs::write(&manifest, serde_json::to_vec(&source)?)?;
    let registry = root.path().join("assets/.zeph-runtime-locations.json");
    let mapping = serde_json::to_vec(&json!({"version":1,"locations":[
        {"id":"ui/level-finish-ui-2","path":"ui/moved.json"},
        {"id":"ui/other","path":"ui/level-finish-ui-3.json"}
    ]}))?;
    fs::write(&registry, &mapping)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    editor.invoke_action(FIRST_PERSON_RIG, None)?;
    for name in [
        "ui/level-finish-ui",
        "ui/level-finish-ui-2",
        "ui/level-finish-ui-3",
    ] {
        let project = editor.session.project();
        assert!(
            project
                .validate_runtime_ui_creation("level", &AssetId::parse(name)?)
                .is_err()
        );
    }
    editor.invoke_action(ADD_GOAL, None)?;
    let setup = editor.goal_setup.take().unwrap();
    let id = AssetId::parse("ui/level-finish-ui-4")?;
    assert_eq!(setup.new_document.as_ref(), Some(&id));
    editor.apply_goal_setup(&setup)?;
    editor.save_project()?;
    drop(editor);
    let project = Project::load_manifest(&manifest)?;
    assert_eq!(project.scenes[0].runtime_ui_id(), Some(&id));
    let other = project.scenes[1].runtime_ui_id().unwrap();
    assert_eq!(other.as_str(), "ui/level-finish-ui");
    assert_eq!(
        project.runtime_ui(other).unwrap().nodes[0].text,
        "Garden only"
    );
    assert_eq!(fs::read(registry)?, mapping);
    Ok(())
}

#[test]
fn goal_setup_reserves_suffix_space_and_propagates_registry_errors() -> Result<()> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("assets/ui");
    fs::create_dir_all(&directory)?;
    let scene = "x".repeat(250);
    let manifest = root.path().join("project.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Goals","default_scene":scene,
            "scenes":[{"id":scene,"title":"Long","background":[0,0,0],
                       "geometry":{"type":"entities","entities":[]}}]
        }))?,
    )?;
    let project = Project::load_manifest(&manifest)?;
    for n in 1..=10 {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        let name = format!("{}-finish-ui{suffix}", &scene[..237 - suffix.len()]);
        let id = project.next_finish_document(&scene)?;
        assert_eq!(id.as_str(), format!("ui/{name}"));
        fs::write(directory.join(format!("{name}.json")), b"occupied")?;
    }
    fs::write(
        root.path().join("assets/.zeph-runtime-locations.json"),
        b"[",
    )?;
    assert!(project.next_finish_document(&scene).is_err());
    Ok(())
}
