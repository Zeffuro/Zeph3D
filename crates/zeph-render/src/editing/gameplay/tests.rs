use crate::editing::{EditCommand, EditSession, RuntimeUiEdit};

use super::*;

fn project() -> Result<EditSession> {
    EditSession::read_manifest(
        &br#"{
          "version":1,"title":"Counter","default_scene":"first",
          "scenes":[
            {"id":"first","title":"First","background":[0,0,0],
             "geometry":{"type":"entities","entities":[]},
             "runtime_ui":{"document":"ui/score","font":"texture/canvas-font"}},
            {"id":"second","title":"Second","background":[0,0,0],
             "geometry":{"type":"entities","entities":[],"gameplay_integers":{"second_value":7}},
             "runtime_ui":{"document":"ui/score","font":"texture/canvas-font"}}
          ],
          "runtime_ui_overrides":{
            "ui/score":{"schema_version":1,
              "nodes":[{"id":3,"kind":{"type":"label"},"text":"Static"},{"id":4,"kind":{"type":"label"},"text":"Another"}]}
          }
        }"#[..],
    )
}

#[test]
fn script_widget_names_are_scene_local_and_undoable() -> Result<()> {
    let mut session = project()?;
    let name = |widget, name: Option<&str>| EditCommand::SetScriptWidget {
        scene: "first".into(),
        widget,
        name: name.map(str::to_owned),
    };
    assert!(
        session
            .execute_for_scene(name(3, Some("hud-label")), "first")?
            .runtime_ui
    );
    let bound = session.manifest_json()?;
    for invalid in [
        name(4, Some("hud-label")),
        name(4, Some("4hud")),
        name(5, Some("other")),
    ] {
        assert!(session.execute(invalid).is_err());
        assert_eq!(session.manifest_json()?, bound);
    }
    let reopened = EditSession::read_manifest(bound.as_slice())?;
    assert_eq!(
        reopened.project().scenes[0].script_widget_name(3),
        Some("hud-label")
    );
    assert_eq!(reopened.project().scenes[1].script_widget_name(3), None);
    let document = session.project().scenes[0].runtime_ui_id().unwrap().clone();
    let delete = EditCommand::EditRuntimeUi {
        document,
        operation: RuntimeUiEdit::DeleteWidget { widget: 3 },
    };
    assert!(session.execute(delete.clone()).is_err());
    session.execute(name(3, None))?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, bound);
    session.execute(EditCommand::Redo {})?;
    session.execute(delete)?;
    Ok(())
}

fn set(value: Option<i32>) -> EditCommand {
    EditCommand::SetGameplayValue {
        scene: "first".into(),
        name: "score".into(),
        value: value.map(GameplayValue::Integer),
    }
}

fn bind(variable: Option<&str>) -> EditCommand {
    bind_widget(3, variable)
}

fn bind_widget(widget: WidgetId, variable: Option<&str>) -> EditCommand {
    EditCommand::SetHudGameplayLabel {
        scene: "first".into(),
        widget,
        binding: variable.map(|variable| HudGameplayLabelBinding {
            variable: variable.into(),
            prefix: "Score: ".into(),
        }),
    }
}

#[test]
fn gameplay_visibility_validates_scope_and_preserves_history() -> Result<()> {
    let mut session = project()?;
    let binding = |widget, variable: &str| EditCommand::SetWidgetGameplayVisibility {
        scene: "first".into(),
        widget,
        binding: Some(GameplayVisibilityBinding {
            variable: variable.into(),
            visible_when: false,
        }),
    };
    session.execute(set(Some(0)))?;
    session.execute(EditCommand::SetGameVariable {
        name: "show".into(),
        value: Some(GameplayValue::Toggle(true)),
    })?;
    let unbound = session.manifest_json()?;
    assert!(session.execute(binding(3, "score")).is_err());
    assert!(session.execute(binding(8, "game/show")).is_err());
    assert_eq!(session.manifest_json()?, unbound);

    assert!(
        session
            .execute_for_scene(binding(3, "game/show"), "first")?
            .runtime_ui
    );
    let bound = session.manifest_json()?;
    let reopened = EditSession::read_manifest(bound.as_slice())?;
    assert_eq!(
        reopened.project().scenes[0].gameplay_visibility(3),
        Some(GameplayVisibilityBinding {
            variable: "game/show".into(),
            visible_when: false,
        }),
    );
    assert!(
        reopened.project().scenes[1]
            .gameplay_visibility(3)
            .is_none()
    );
    let document = session.project().scenes[0].runtime_ui_id().unwrap().clone();
    assert!(
        session
            .execute(EditCommand::EditRuntimeUi {
                document,
                operation: RuntimeUiEdit::DeleteWidget { widget: 3 },
            })
            .is_err()
    );
    assert!(
        session
            .execute(EditCommand::SetGameVariable {
                name: "show".into(),
                value: None,
            })
            .is_err()
    );
    assert_eq!(session.manifest_json()?, bound);
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "first")?
            .runtime_ui
    );
    assert_eq!(session.manifest_json()?, unbound);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, bound);
    Ok(())
}

#[test]
fn gameplay_authoring_keeps_original_order_when_a_transaction_rebinds_the_same_labels() -> Result<()>
{
    let mut session = project()?;
    session.execute(set(Some(0)))?;
    session.execute(bind(Some("score")))?;
    session.execute(bind_widget(4, Some("score")))?;
    let before = session.manifest_json()?;
    session.begin_transaction()?;
    session.preview_transaction([bind(None), bind(Some("score"))])?;
    assert!(!session.commit_transaction()?);
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}

#[test]
fn gameplay_authoring_is_scene_local_and_keeps_history_and_fallback_text() -> Result<()> {
    let mut session = project()?;
    let before = session.manifest_json()?;
    assert!(session.execute(bind(Some("second_value"))).is_err());
    session.execute(set(Some(-13)))?;
    let added = session.revision();
    assert!(
        !session
            .execute_for_scene(set(Some(-13)), "first")?
            .runtime_ui
    );
    assert_eq!(session.revision(), added);
    assert!(
        session
            .execute_for_scene(bind(Some("score")), "first")?
            .runtime_ui
    );
    let applied = session.manifest_json()?;
    assert!(
        session
            .execute(set(None))
            .unwrap_err()
            .to_string()
            .contains("Unbind")
    );
    let document = session.project().scenes[0].runtime_ui_id().unwrap().clone();
    assert!(
        session
            .execute(EditCommand::EditRuntimeUi {
                document: document.clone(),
                operation: RuntimeUiEdit::DeleteWidget { widget: 3 },
            })
            .is_err()
    );
    assert_eq!(session.manifest_json()?, applied);
    let reopened = EditSession::read_manifest(applied.as_slice())?;
    let project = reopened.project();
    assert_eq!(
        project.scenes[0].entities().unwrap().gameplay_values["score"],
        GameplayValue::Integer(-13)
    );
    assert_eq!(
        project.scenes[0].hud_gameplay_label(3).unwrap().prefix,
        "Score: "
    );
    assert_eq!(project.scenes[1].hud_gameplay_label(3), None);
    assert_eq!(
        project.runtime_ui(&document).unwrap().nodes[0].text,
        "Static"
    );
    session.execute(bind(None))?;
    session.execute(set(None))?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Undo {})?;
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "first")?
            .runtime_ui
    );
    assert_eq!(session.manifest_json()?, applied);
    session.execute(EditCommand::Redo {})?;
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}

#[test]
fn gameplay_authoring_coalesces_with_entity_edits_and_rejects_bad_drafts() -> Result<()> {
    let mut session = project()?;
    let before = session.manifest_json()?;
    session.begin_transaction()?;
    let entity = serde_json::from_str(r#"{"id":"pickup","name":"Pickup"}"#)?;
    session.preview_transaction([
        set(Some(3)),
        EditCommand::CreateEntity {
            scene: "first".into(),
            entity,
        },
        bind(Some("score")),
        set(Some(4)),
    ])?;
    assert!(session.commit_transaction()?);
    let after = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, after);
    session.begin_transaction()?;
    assert!(
        session
            .preview_transaction([
                bind(None),
                EditCommand::SetGameplayValue {
                    scene: "first".into(),
                    name: "Invalid!".into(),
                    value: Some(GameplayValue::Integer(5)),
                }
            ])
            .is_err()
    );
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, after);
    Ok(())
}

#[test]
fn typed_gameplay_values_round_trip_and_keep_bound_types_stable() -> Result<()> {
    let mut session = project()?;
    let edit = |name: &str, value| EditCommand::SetGameplayValue {
        scene: "first".into(),
        name: name.into(),
        value: Some(value),
    };
    session.execute(edit("armed", GameplayValue::Toggle(false)))?;
    session.execute(edit(
        "rate",
        GameplayValue::Number(crate::GameplayNumber::ONE),
    ))?;
    session.execute(edit(
        "objective",
        GameplayValue::Text("Find the beacon".into()),
    ))?;
    session.execute(bind(Some("objective")))?;
    let before = session.manifest_json()?;
    assert!(
        session
            .execute(edit("objective", GameplayValue::Toggle(true)))
            .is_err()
    );
    assert!(
        session
            .execute(edit("objective", GameplayValue::Text("x".repeat(65))))
            .is_err()
    );
    assert_eq!(session.manifest_json()?, before);
    let reopened = EditSession::read_manifest(before.as_slice())?;
    let values = &reopened.project().scenes[0]
        .entities()
        .unwrap()
        .gameplay_values;
    assert_eq!(values["armed"], GameplayValue::Toggle(false));
    assert_eq!(values["rate"].number(), Some(1.0));
    assert_eq!(values["rate"].integer(), None);
    assert_eq!(
        values["objective"],
        GameplayValue::Text("Find the beacon".into())
    );
    assert_eq!(
        reopened.project().scenes[1]
            .entities()
            .unwrap()
            .gameplay_values["second_value"],
        GameplayValue::Integer(7)
    );
    Ok(())
}

#[test]
fn gameplay_button_actions_resolve_per_scene_and_run_once_per_activation() -> Result<()> {
    use crate::{GameplayValueAction as Action, SceneRenderer};
    use zeph_ui::menu::Command;

    let mut session = project()?;
    let id = AssetId::parse("gameplay/bump-score")?;
    let document = AssetId::parse("ui/score")?;
    let edit =
        |scene: &str, variable: &str, action: Option<Action>| EditCommand::SetGameplayUiAction {
            scene: scene.into(),
            id: id.clone(),
            binding: action.map(|action| GameplayUiAction {
                variable: variable.into(),
                action,
            }),
        };
    let button = || -> Result<_> {
        let node = serde_json::from_value(serde_json::json!({
            "id": 8, "layer": "pause", "text": "Add",
            "kind": {"type": "button", "intent": {"host_action": {"id": id}}},
            "layout": {"size": [100, 30]}
        }))?;
        Ok(EditCommand::EditRuntimeUi {
            document: document.clone(),
            operation: RuntimeUiEdit::AddWidget { node },
        })
    };
    session.execute(set(Some(11)))?;
    let add = Some(Action::AddInteger { amount: 1 });
    assert!(
        session
            .execute(edit("first", "missing", add.clone()))
            .is_err()
    );
    assert!(
        session
            .execute(edit(
                "first",
                "score",
                Some(Action::DivideInteger { divisor: 0 })
            ))
            .is_err()
    );
    session.execute(edit("first", "score", add))?;
    assert!(session.execute(button()?).is_err());
    session.execute(edit(
        "second",
        "second_value",
        Some(Action::MultiplyInteger { factor: 3 }),
    ))?;
    session.execute(button()?)?;
    assert!(session.execute(set(None)).is_err());
    assert!(session.execute(edit("first", "score", None)).is_err());
    let authored = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, authored);

    let reopened = EditSession::read_manifest(authored.as_slice())?;
    for (index, variable, initial, result) in [(0, "score", 11, 12), (1, "second_value", 7, 21)] {
        let mut scene = SceneRenderer::new(reopened.project(), index)?;
        assert_eq!(scene.gameplay_integer(variable), Some(initial));
        let menu = scene.menu_mut().unwrap();
        menu.layout([640.0, 480.0], [0.0; 4])?;
        menu.command(Command::Pause)?;
        assert!(menu.is_paused());
        assert_eq!(menu.snapshot().focus, Some(8));
        menu.command(Command::Activate)?;
        assert!(scene.dispatch_gameplay_ui_actions()?);
        assert!(!scene.dispatch_gameplay_ui_actions()?);
        assert_eq!(scene.gameplay_integer(variable), Some(result));
    }
    Ok(())
}
