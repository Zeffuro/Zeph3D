use super::*;

#[test]
fn shared_gameplay_graph_inspector_commands_dispatch_through_editor_actions() -> Result<()> {
    let project: &[u8] = br#"{
        "version":1,"title":"Relays","default_scene":"room",
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"relay","name":"Relay",
                "components":[{"type":"zeph/behavior-state-machine","version":1,
                    "fields":{"initial":"Ready","states":[{"name":"Ready"}]}}]}]}}]
    }"#;
    let session = zeph_render::editing::EditSession::read_manifest(project)?;
    let mut editor = Editor::from_session(session, Path::new("."), None);
    let id = zeph_asset::AssetId::parse("behavior-graph/relay")?;
    editor.execute(EditCommand::ShareBehaviorGraph {
        scene: "room".into(),
        entity: "relay".into(),
        id: id.clone(),
    });
    assert_eq!(
        editor.session.project().behavior_graphs()[&id].initial,
        "Ready"
    );
    editor.execute(EditCommand::SetBehaviorGraph {
        id: id.clone(),
        graph: Box::default(),
    });
    assert_eq!(
        editor.session.project().behavior_graphs()[&id].initial,
        "State 1"
    );
    editor.invoke_action(UNDO, None)?;
    assert_eq!(
        editor.session.project().behavior_graphs()[&id].initial,
        "Ready"
    );
    Ok(())
}

#[test]
fn indexed_material_history_rebuilds_preview_at_current_tick() -> Result<()> {
    use super::super::PreviewRestart;
    use zeph_render::editing::EditSession;

    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(
        &br#"{
            "version":1,"title":"Project","default_scene":"grid",
            "scenes":[{"id":"grid","title":"Grid","background":[0,0,0],
                "geometry":{"type":"mesh_visibility","mesh":"mesh/panel","side":64,"cooked_materials":true}}]
        }"#[..],
    )?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.restart_preview = None;
    let id = "set_visibility_materials";
    editor.invoke_action(
        id,
        Some(parse_arguments(
            lookup(id)?,
            r#"{"scene":"grid","cooked_materials":false}"#,
        )?),
    )?;
    assert_eq!(editor.visibility_materials(), Some(false));
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.visibility_materials(), Some(true));
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.visibility_materials(), Some(false));
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    Ok(())
}

#[test]
fn action_arguments_use_the_existing_command_schema() -> Result<()> {
    assert!(lookup("missing-action").is_err());
    let rename = lookup(RENAME)?;
    assert!(parse_arguments(rename, r#"{"scene":"scene","entity":"cube"}"#).is_err());
    assert!(parse_arguments(rename, r#"{"command":"undo"}"#).is_err());
    let command = parse_arguments(
        rename,
        r#"{"scene":"scene","entity":"cube","name":"Edited cube"}"#,
    )?;
    assert_eq!(command_action(&command), RENAME);
    assert!(matches!(command, EditCommand::RenameEntity { name, .. } if name == "Edited cube"));
    Ok(())
}

#[test]
fn argument_and_widget_dispatch_share_history_and_reject_wrong_actions() -> Result<()> {
    use zeph_render::editing::EditSession;
    const PROJECT: &[u8] = br#"{
        "version":1,"title":"Project","default_scene":"triangle",
        "scenes":[{"id":"triangle","title":"Triangle","background":[0,0,0],"geometry":{"type":"triangle"}}]
    }"#;
    let mut editor =
        Editor::from_session(EditSession::read_manifest(PROJECT)?, Path::new("."), None);
    let original = editor.session.manifest_json()?;
    editor.invoke_action(UNDO, None)?;
    let action = lookup("set_project_title")?;
    let command = parse_arguments(action, r#"{"title":"Updated"}"#)?;
    assert!(editor.invoke_action(UNDO, Some(command.clone())).is_err());
    assert_eq!(editor.session.manifest_json()?, original);
    editor.execute(command.clone());
    let edited = editor.session.manifest_json()?;
    assert_ne!(edited, original);
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, original);
    editor.invoke_action(action.id, Some(command))?;
    assert_eq!(editor.session.manifest_json()?, edited);
    assert!(!editor.session.can_redo());
    Ok(())
}

#[test]
fn editor_undo_and_redo_at_history_limits_leave_the_scene_quiet() -> Result<()> {
    use zeph_render::editing::EditSession;

    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(&br#"{
        "version":1,"title":"Project","default_scene":"triangle",
        "scenes":[{"id":"triangle","title":"Triangle","background":[0,0,0],"geometry":{"type":"triangle"}}]
    }"#[..])?;
    let mut editor = Editor::from_session(session, root.path(), None);
    let original = editor.session.manifest_json()?;
    let revision = editor.session.revision();
    editor.restart_preview = None;
    let context = egui::Context::default();
    let modifiers = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    for _ in 0..5 {
        for key in [egui::Key::Z, egui::Key::Y] {
            let input = egui::RawInput {
                focused: true,
                modifiers,
                events: [true, false]
                    .map(|pressed| egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat: false,
                        modifiers,
                    })
                    .to_vec(),
                ..Default::default()
            };
            let _ = context.run_ui(input, |ui| editor.handle_shortcut(ui.ctx()));
        }
    }
    editor.execute(EditCommand::Undo {});
    editor.execute(EditCommand::Redo {});
    assert!(editor.error.is_none());
    assert!(editor.restart_preview.is_none());
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(editor.unavailable(lookup(UNDO)?, true).is_some());
    assert!(editor.unavailable(lookup(REDO)?, true).is_some());
    editor.session.begin_transaction()?;
    assert!(editor.invoke_action(UNDO, None).is_err());
    assert!(editor.invoke_action(REDO, None).is_err());
    editor.session.cancel_transaction()?;
    Ok(())
}

#[test]
fn entity_hdr_history_rebuilds_preview_and_clears_disabled_view() -> Result<()> {
    use super::super::PreviewRestart;
    use zeph_render::{LightingView, editing::EditSession};

    let root = tempfile::tempdir()?;
    let mut editor = Editor::from_session(
        EditSession::read_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"workshop",
                "scenes":[
                    {"id":"workshop","title":"Workshop","background":[0,0,0],
                        "geometry":{"type":"entities","entities":[
                            {"id":"cube","name":"Cube","visual":{"type":"cube"}}
                        ]}},
                    {"id":"legacy","title":"Legacy","background":[0,0,0],
                        "geometry":{"type":"hdr_lighting","asset":"mesh/beacon","exposure_ev":0,"sun_intensity":1}}
                ]
            }"#
            .as_slice(),
        )?,
        root.path(),
        None,
    );
    let action = lookup(SET_ENTITY_HDR)?;
    assert!(editor.unavailable(action, true).is_none());
    assert!(editor.unavailable(lookup(SET_FOG)?, true).is_some());
    let input = editor.default_arguments(action)?;
    assert!(input["hdr"].is_object());
    editor.restart_preview = None;
    editor.invoke_action(
        SET_ENTITY_HDR,
        Some(parse_arguments(action, &input.to_string())?),
    )?;
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    assert!(editor.unavailable(lookup(SET_FOG)?, true).is_none());
    editor.set_lighting_preview(LightingView::Fog, true)?;

    let mut input = editor.default_arguments(action)?;
    let initial_exposure = editor.hdr().unwrap().exposure_ev;
    input["hdr"]["exposure_ev"] = json!(9.0);
    let revision = editor.session.revision();
    assert!(
        editor
            .invoke_action(
                SET_ENTITY_HDR,
                Some(parse_arguments(action, &input.to_string())?)
            )
            .is_err()
    );
    assert_eq!(editor.session.revision(), revision);
    assert!(editor.restart_preview.is_none());
    assert_eq!(editor.lighting_preview, Some(LightingView::Fog));

    input["hdr"]["exposure_ev"] = json!(2.5);
    editor.invoke_action(
        SET_ENTITY_HDR,
        Some(parse_arguments(action, &input.to_string())?),
    )?;
    assert_eq!(editor.hdr().unwrap().exposure_ev, 2.5);
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.hdr().unwrap().exposure_ev, initial_exposure);
    assert!(matches!(
        editor.restart_preview.take(),
        Some(PreviewRestart::PreserveTick)
    ));
    assert_eq!(editor.lighting_preview, Some(LightingView::Fog));

    editor.invoke_action(UNDO, None)?;
    assert!(editor.hdr().is_none());
    assert!(editor.lighting_preview.is_none());
    editor.invoke_action(REDO, None)?;
    editor.set_lighting_preview(LightingView::Fog, true)?;
    editor.execute(EditCommand::SetEntityHdr {
        scene: "workshop".into(),
        hdr: None,
    });
    assert!(editor.hdr().is_none());
    assert!(editor.lighting_preview.is_none());
    editor.invoke_action(UNDO, None)?;
    editor.set_lighting_preview(LightingView::Fog, true)?;
    editor.invoke_action(REDO, None)?;
    assert!(editor.lighting_preview.is_none());

    editor.invoke_action(UNDO, None)?;
    editor.set_lighting_preview(LightingView::Fog, true)?;
    editor.select("legacy".into());
    assert!(editor.unavailable(action, true).is_some());
    assert!(editor.unavailable(lookup(SET_FOG)?, true).is_none());
    assert!(editor.lighting_preview.is_none());
    Ok(())
}
