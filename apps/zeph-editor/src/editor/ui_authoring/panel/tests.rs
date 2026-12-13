use std::path::Path;

use anyhow::Result;
use eframe::egui;
use zeph_render::editing::{EditCommand, EditSession, RuntimeUiEdit};
use zeph_ui::{Layer, WidgetId};

use super::super::{WidgetSelection, document_for_scene};
use crate::editor::{Document, Editor};

mod button_appearance;
mod compact;
mod document_width;
mod image_drop;
mod linked_scope;
mod scene_switch;
mod typography;

struct WidgetPanel {
    editor: Editor,
    context: egui::Context,
    widget: WidgetId,
    hierarchy: bool,
    inspector: bool,
    inspector_width: Option<f32>,
    screen_size: egui::Vec2,
    _scratch: tempfile::TempDir,
}

impl WidgetPanel {
    fn new(widget: WidgetId) -> Result<Self> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        Self::with_session(
            EditSession::load(&root)?,
            tempfile::tempdir()?,
            "title-screen",
            widget,
        )
    }

    fn with_session(
        session: EditSession,
        scratch: tempfile::TempDir,
        scene: &str,
        widget: WidgetId,
    ) -> Result<Self> {
        let mut editor = Editor::from_session(session, scratch.path(), None);
        editor.activate_scene_tab(scene.into())?;
        editor.open_ui_authoring()?;
        let (document, _) = document_for_scene(&editor.session, &editor.selected).unwrap();
        editor.select_ui_widget(Some(WidgetSelection {
            document: document.clone(),
            widget,
        }))?;
        let mut panel = Self {
            editor,
            context: egui::Context::default(),
            widget,
            hierarchy: false,
            inspector: false,
            inspector_width: None,
            screen_size: egui::vec2(640.0, 900.0),
            _scratch: scratch,
        };
        panel.draw(Vec::new());
        Ok(panel)
    }

    fn draw(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    self.screen_size,
                )),
                events,
                ..Default::default()
            },
            |ui| {
                if self.hierarchy {
                    ui.columns(2, |columns| {
                        self.editor.hierarchy(&mut columns[0]);
                        self.editor.ui_authoring_panel(&mut columns[1]);
                    });
                } else if let Some(width) = self.inspector_width {
                    egui::Panel::right("test-narrow-inspector")
                        .resizable(false)
                        .exact_size(width)
                        .show(ui, |ui| self.editor.ui_authoring_inspector(ui));
                } else if self.inspector {
                    self.editor.ui_authoring_inspector(ui);
                } else {
                    self.editor.ui_authoring_panel(ui);
                }
            },
        )
    }

    fn find_position(&mut self, label: &str) -> Option<egui::Pos2> {
        self.positions(label)
            .into_iter()
            .max_by(|a, b| a.x.total_cmp(&b.x))
    }

    fn positions(&mut self, label: &str) -> Vec<egui::Pos2> {
        self.clipped_positions(label, false)
    }

    fn clipped_positions(&mut self, label: &str, visible_only: bool) -> Vec<egui::Pos2> {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        self.draw(Vec::new())
            .shapes
            .iter()
            .filter_map(|shape| {
                let bounds = find(&shape.shape, label)?;
                (!visible_only || shape.clip_rect.contains_rect(bounds)).then(|| bounds.center())
            })
            .collect()
    }

    fn position(&mut self, label: &str) -> egui::Pos2 {
        self.find_position(label)
            .unwrap_or_else(|| panic!("Cannot locate {label}"))
    }

    fn click(&mut self, label: &str) {
        let pos = self.position(label);
        self.click_at(pos);
    }

    fn click_at(&mut self, pos: egui::Pos2) {
        self.draw(vec![egui::Event::PointerMoved(pos), primary(pos, true)]);
        self.draw(vec![primary(pos, false)]);
    }

    fn replace_text(&mut self, text: &str) {
        self.draw(vec![
            key(egui::Key::A, egui::Modifiers::COMMAND, true),
            egui::Event::Text(text.into()),
            key(egui::Key::A, egui::Modifiers::COMMAND, false),
        ]);
    }

    fn press(&mut self, button: egui::Key) {
        self.draw(vec![
            key(button, egui::Modifiers::NONE, true),
            key(button, egui::Modifiers::NONE, false),
        ]);
    }

    fn saved(&self) -> &zeph_ui::Node {
        let (_, document) =
            document_for_scene(&self.editor.session, &self.editor.selected).unwrap();
        document
            .nodes
            .iter()
            .find(|node| node.id == self.widget)
            .unwrap()
    }

    fn undo(&mut self) -> Result<()> {
        self.editor.apply_edit(EditCommand::Undo {})
    }
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn linked_component_name_accepts_pointer_focus_and_submits_once() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.inspector = true;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    for submit_with_enter in [true, false] {
        panel.click("Actions");
        let create = panel.position("Create linked component…");
        panel.draw(vec![egui::Event::PointerMoved(create)]);
        panel.click("component-name");
        panel.replace_text("menu-button");
        assert!(panel.find_position("menu-button").is_some());
        if submit_with_enter {
            panel.press(egui::Key::Enter);
        } else {
            panel.click("Create component");
        }
        assert!(
            panel
                .editor
                .session
                .project()
                .ui_component_names()
                .any(|name| name == "menu-button")
        );
        assert!(panel.find_position("Create component").is_none());
        panel.undo()?;
        assert!(!panel.editor.session.can_undo());
    }
    Ok(())
}

#[test]
fn runtime_ui_inspector_searches_widget_properties_without_changing_selection() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.inspector = true;
    let title = panel.position("Widget #5");
    let search = panel.position("Search properties");
    assert!(title.y < search.y);
    assert!(panel.find_position("ui/title-screen").is_none());
    assert!(panel.find_position("Layout").is_some());

    panel.click("Search properties");
    panel.replace_text("focus links");
    assert!(panel.find_position("Focus links").is_some());
    assert!(panel.find_position("Up").is_some());
    assert!(panel.find_position("Layout").is_none());
    assert!(panel.find_position("Typography").is_none());
    assert_eq!(
        panel
            .editor
            .selected_ui_widget()
            .map(|selected| selected.widget),
        Some(5)
    );
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_inspector_validates_edits_and_clears_script_name() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.inspector = true;
    panel.click("Search properties");
    panel.replace_text("script name");
    panel.click("e.g. health-bar");
    panel.replace_text("Health Bar");
    panel.press(egui::Key::Enter);
    assert!(panel.editor.inspect_ui_authoring()?["script_widget_name"].is_null());
    assert!(!panel.editor.session.can_undo());
    assert!(
        panel
            .editor
            .ui_authoring
            .script_name
            .error()
            .is_some_and(|error| error.contains("Invalid script name"))
    );

    panel.click("Health Bar");
    panel.replace_text("health_bar");
    panel.press(egui::Key::Enter);
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["script_widget_name"],
        "health_bar"
    );
    panel.click("health_bar");
    panel.replace_text("settings-button");
    panel.click("script name");
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["script_widget_name"],
        "settings-button"
    );

    panel.click("settings-button");
    panel.draw(vec![
        key(egui::Key::A, egui::Modifiers::COMMAND, true),
        key(egui::Key::Backspace, egui::Modifiers::NONE, true),
    ]);
    panel.press(egui::Key::Enter);
    assert!(panel.editor.inspect_ui_authoring()?["script_widget_name"].is_null());
    panel.undo()?;
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["script_widget_name"],
        "settings-button"
    );
    panel.undo()?;
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["script_widget_name"],
        "health_bar"
    );
    panel.undo()?;
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_inspector_binds_and_reverses_gameplay_visibility() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.editor.apply_edit(EditCommand::SetGameplayValue {
        scene: "title-screen".into(),
        name: "unlocked".into(),
        value: Some(zeph_render::GameplayValue::Toggle(false)),
    })?;
    let binding = |panel: &WidgetPanel| {
        let project = panel.editor.session.project();
        project.scenes[project.scene_index(Some("title-screen")).unwrap()].gameplay_visibility(5)
    };
    panel.click("Gameplay visibility");
    panel.click("Use widget settings");
    panel.click("unlocked");
    assert_eq!(
        binding(&panel),
        Some(zeph_render::GameplayVisibilityBinding {
            variable: "unlocked".into(),
            visible_when: true,
        })
    );
    panel.click("Off");
    assert!(!binding(&panel).unwrap().visible_when);
    panel.undo()?;
    assert!(binding(&panel).unwrap().visible_when);
    panel.undo()?;
    assert!(binding(&panel).is_none());
    Ok(())
}

fn key(key: egui::Key, modifiers: egui::Modifiers, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

#[test]
fn linked_runtime_ui_panel_reuses_another_scene_document() -> Result<()> {
    let mut panel = WidgetPanel::new(3)?;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    panel.editor.document = Some(Document::load(&root)?.0);
    panel.editor.apply_edit(EditCommand::CreateScene {
        id: "linked-title".into(),
        title: "Linked Title".into(),
    })?;
    panel.click("Use existing");
    panel.click("Choose a scene");
    panel.click("Signal Workshop / ui/title-screen");
    panel.click("Link document");
    let state = panel.editor.inspect_ui_authoring()?;
    assert_eq!(state["document_id"], "ui/title-screen");
    assert_eq!(state["startup_page"], "pause");
    let shared = panel.position("Shared document");
    let startup = panel.position("Document startup page");
    let local = panel.position("This scene");
    let scene_startup = panel.position("This scene starts on");
    assert!(shared.y < startup.y && startup.y < local.y && local.y < scene_startup.y);
    assert!(
        panel
            .find_position("Document edits apply to 2 scenes.")
            .is_some()
    );

    panel.click("Document default (Pause)");
    panel.click("HUD");
    let state = panel.editor.inspect_ui_authoring()?;
    assert_eq!(state["startup_page"], "hud");
    assert_eq!(state["document"]["startup_layer"], "pause");
    let (id, _) = document_for_scene(&panel.editor.session, "linked-title").unwrap();
    panel.editor.apply_ui_panel_edit(
        id.clone(),
        RuntimeUiEdit::AddPage {
            page: Layer::named("entry")?,
        },
    )?;
    panel.click("Pause");
    panel.click("entry");
    let state = panel.editor.inspect_ui_authoring()?;
    assert_eq!(state["document"]["startup_layer"], "entry");
    assert_eq!(state["startup_page"], "hud");
    panel.editor.activate_scene_tab("title-screen".into())?;
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["startup_page"],
        "entry"
    );
    let (id, _) = document_for_scene(&panel.editor.session, "title-screen").unwrap();
    panel.editor.select_ui_widget(Some(WidgetSelection {
        document: id.clone(),
        widget: 3,
    }))?;
    panel.editor.activate_scene_tab("linked-title".into())?;
    let state = panel.editor.inspect_ui_authoring()?;
    assert_eq!(state["preview"]["settings"]["layer"], "hud");
    assert!(state["selection"].is_null());
    panel.undo()?;
    panel.undo()?;
    panel.undo()?;
    assert_eq!(
        panel.editor.inspect_ui_authoring()?["startup_page"],
        "pause"
    );
    panel.undo()?;
    assert!(panel.editor.inspect_ui_authoring()?["document"].is_null());
    Ok(())
}

#[test]
fn runtime_ui_text_style_controls_create_link_edit_and_make_local() -> Result<()> {
    let mut panel = WidgetPanel::new(3)?;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.click("Create style…");
    panel.click("e.g. menu-title");
    panel.replace_text("MeNu-Text");
    panel.click("Create and link");
    assert_eq!(panel.saved().text_style.as_deref(), Some("menu-text"));

    let (document, _) = document_for_scene(&panel.editor.session, &panel.editor.selected).unwrap();
    panel.editor.select_ui_widget(Some(WidgetSelection {
        document: document.clone(),
        widget: 5,
    }))?;
    panel.widget = 5;
    panel.click("Local");
    panel.click("menu-text");
    assert_eq!(panel.saved().text_style.as_deref(), Some("menu-text"));
    panel.click("Manage text styles");
    panel.click("Outline and shadow");
    panel.click("Outline");
    panel.click("Done");
    let (_, document) = document_for_scene(&panel.editor.session, &panel.editor.selected).unwrap();
    assert!(
        document.text_styles["menu-text"]
            .text_effects
            .outline
            .is_none()
    );
    panel.click("Manage text styles");
    panel.click("Apply to all linked widgets");
    let (_, document) = document_for_scene(&panel.editor.session, &panel.editor.selected).unwrap();
    assert!(
        document.text_styles["menu-text"]
            .text_effects
            .outline
            .is_some()
    );

    panel.click("Done");
    panel.click("menu-text");
    panel.click("Make local");
    assert!(panel.saved().text_style.is_none());
    assert!(panel.saved().text_effects.outline.is_some());
    panel.undo()?;
    assert_eq!(panel.saved().text_style.as_deref(), Some("menu-text"));
    Ok(())
}

#[test]
fn runtime_ui_widget_applies_text_on_enter_and_blur_with_one_undo_each() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.click("Settings");
    panel.editor.preview_pending = false;
    panel.replace_text("Options");
    assert_eq!(panel.saved().text, "Settings");
    assert_eq!(panel.editor.ui_preview_text(), Some((5, "Options")));
    assert!(panel.editor.preview_pending);
    assert!(!panel.editor.session.can_undo());
    panel.press(egui::Key::Enter);
    assert_eq!(panel.saved().text, "Options");
    assert_eq!(panel.editor.ui_preview_text(), None);

    panel.click("Options");
    panel.replace_text("Configure");
    panel.click("Widgets");
    assert_eq!(panel.saved().text, "Configure");
    assert!(!panel.editor.ui_authoring.show_widget_properties);

    panel.undo()?;
    assert_eq!(panel.saved().text, "Options");
    panel.undo()?;
    assert_eq!(panel.saved().text, "Settings");
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_widget_applies_accessible_caption_as_one_edit() -> Result<()> {
    use egui::accesskit::{Action, ActionData, ActionRequest, TreeId};

    let mut panel = WidgetPanel::new(5)?;
    panel.context.enable_accesskit();
    panel.click("Settings");
    let id = panel.context.memory(|memory| memory.focused()).unwrap();
    let target_node = id.accesskit_id();
    let revision = panel.editor.session.revision();
    let output = panel.draw(vec![egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::SetValue,
        target_tree: TreeId::ROOT,
        target_node,
        data: Some(ActionData::Value("Options\r\nand controls".into())),
    })]);

    assert_eq!(panel.saved().text, "Settings");
    assert_eq!(
        panel.editor.ui_preview_text(),
        Some((5, "Options and controls"))
    );
    assert_eq!(panel.editor.session.revision(), revision);
    assert!(
        output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .iter()
            .any(|(id, node)| {
                *id == target_node
                    && node.supports_action(Action::SetValue)
                    && node.value() == Some("Options and controls")
            })
    );

    panel.press(egui::Key::Enter);
    assert_eq!(panel.saved().text, "Options and controls");
    assert_eq!(panel.editor.session.revision(), revision + 1);
    panel.undo()?;
    assert_eq!(panel.saved().text, "Settings");
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_widget_action_picker_authors_a_restart_and_undoes_it() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.click("Open settings");
    panel.click("Restart scene");
    assert_eq!(
        panel.saved().kind,
        zeph_ui::Widget::Button {
            intent: zeph_ui::Intent::HostAction {
                id: zeph_asset::AssetId::parse("scene/restart")?
            }
        }
    );
    panel.undo()?;
    assert_eq!(
        panel.saved().kind,
        zeph_ui::Widget::Button {
            intent: zeph_ui::Intent::OpenSettings
        }
    );
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_widget_action_picker_edits_named_targets_and_signals() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.editor.apply_edit(EditCommand::SetScriptWidget {
        scene: "title-screen".into(),
        widget: 6,
        name: Some("quit-button".into()),
    })?;
    let operation = zeph_render::WidgetUiOperation::ALL[0];
    let target_action = zeph_ui::Widget::Button {
        intent: zeph_ui::Intent::HostAction {
            id: operation.action_id("quit-button")?,
        },
    };
    panel.click("Open settings");
    panel.click("Widget operations");
    panel.click(operation.label());
    panel.click("quit-button");
    assert_eq!(panel.saved().kind, target_action);
    assert!(panel.find_position("Action ID").is_none());

    panel.click(&format!("{} / quit-button", operation.label()));
    panel.click("Emit UI signal");
    assert_eq!(panel.saved().kind, target_action);
    panel.replace_text("Bad Signal");
    panel.press(egui::Key::Enter);
    assert_eq!(panel.saved().kind, target_action);
    panel.click("Bad Signal");
    panel.replace_text("request-exit");
    panel.press(egui::Key::Enter);
    assert_eq!(
        panel.saved().kind,
        zeph_ui::Widget::Button {
            intent: zeph_ui::Intent::HostAction {
                id: zeph_render::UiButtonAction::signal_id("request-exit")?,
            },
        },
    );
    assert!(panel.find_position("Signal name").is_some());
    assert!(panel.find_position("Action ID").is_none());
    panel.undo()?;
    assert_eq!(panel.saved().kind, target_action);
    panel.undo()?;
    assert_eq!(
        panel.saved().kind,
        zeph_ui::Widget::Button {
            intent: zeph_ui::Intent::OpenSettings,
        },
    );
    Ok(())
}

#[test]
fn runtime_ui_widget_action_picker_fits_a_narrow_inspector_and_searches_targets() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.inspector_width = Some(156.0);
    panel.screen_size = egui::vec2(480.0, 440.0);
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    let target = "quit-button-with-a-script-name-wider-than-the-inspector-field";
    panel.editor.apply_edit(EditCommand::SetScriptWidget {
        scene: "title-screen".into(),
        widget: 6,
        name: Some(target.into()),
    })?;
    panel.click("Search properties");
    panel.replace_text("action");
    panel.click("Open settings");
    assert!(!panel.clipped_positions("Action list", true).is_empty());
    panel.click("Widget operations");
    for operation in zeph_render::WidgetUiOperation::ALL {
        assert!(
            !panel.clipped_positions(operation.label(), true).is_empty(),
            "{} is outside the visible action picker",
            operation.label()
        );
    }
    panel.click("Back");
    panel.replace_text("save");
    assert!(panel.find_position("Restart scene").is_none());
    panel.replace_text("toggle enabled");
    panel.press(egui::Key::Enter);
    assert!(!panel.clipped_positions(target, true).is_empty());
    panel.replace_text("missing");
    assert!(panel.find_position(target).is_none());
    panel.replace_text("quit-button");
    panel.press(egui::Key::Enter);
    assert_eq!(
        panel.saved().kind,
        zeph_ui::Widget::Button {
            intent: zeph_ui::Intent::HostAction {
                id: zeph_render::WidgetUiOperation::ToggleEnabled.action_id(target)?,
            },
        }
    );
    panel.undo()?;
    assert_eq!(
        panel.saved().kind,
        zeph_ui::Widget::Button {
            intent: zeph_ui::Intent::OpenSettings,
        },
    );
    Ok(())
}

#[test]
fn runtime_ui_inspector_edits_ordered_button_actions_without_committing_incomplete_rows()
-> Result<()> {
    use zeph_ui::{Intent, Widget};

    let mut panel = WidgetPanel::new(5)?;
    panel.inspector = true;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.editor.apply_edit(EditCommand::SetScriptWidget {
        scene: "title-screen".into(),
        widget: 6,
        name: Some("quit-button".into()),
    })?;
    let first = zeph_render::WidgetUiOperation::Hide.action_id("quit-button")?;
    let signal = zeph_render::UiButtonAction::signal_id("request-exit")?;
    let mut source = panel.saved().clone();
    source.kind = Widget::Button {
        intent: Intent::HostAction { id: first.clone() },
    };
    let (document, _) = document_for_scene(&panel.editor.session, &panel.editor.selected).unwrap();
    panel.editor.apply_ui_panel_edit(
        document.clone(),
        zeph_render::editing::RuntimeUiEdit::SetWidget { node: source },
    )?;
    let expected = |actions| Widget::Button {
        intent: Intent::ActionList { actions },
    };
    panel.click("Search properties");
    panel.replace_text("action list");
    panel.click("Hide / quit-button");
    panel.click("Action list");
    assert_eq!(panel.saved().kind, expected(vec![first.clone()]));

    panel.click("Add action");
    panel.click("Choose action");
    panel.click("Emit UI signal");
    panel.replace_text("Bad Signal");
    panel.press(egui::Key::Enter);
    assert_eq!(panel.saved().kind, expected(vec![first.clone()]));
    assert!(!panel.editor.finish_ui_widget_input(&panel.context));
    panel.click("Bad Signal");
    panel.replace_text("request-exit");
    panel.press(egui::Key::Enter);
    assert_eq!(
        panel.saved().kind,
        expected(vec![first.clone(), signal.clone()])
    );

    let move_up = panel
        .positions("Move up")
        .into_iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap();
    panel.click_at(move_up);
    assert_eq!(
        panel.saved().kind,
        expected(vec![signal.clone(), first.clone()])
    );
    let remove = panel
        .positions("Remove")
        .into_iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap();
    panel.click_at(remove);
    assert_eq!(panel.saved().kind, expected(vec![signal.clone()]));
    panel.click("Remove");
    assert_eq!(panel.saved().kind, expected(vec![signal.clone()]));
    assert!(!panel.editor.finish_ui_widget_input(&panel.context));
    panel.click("Revert");
    assert!(panel.editor.finish_ui_widget_input(&panel.context));
    panel.undo()?;
    assert_eq!(panel.saved().kind, expected(vec![signal, first]));
    Ok(())
}

#[test]
fn runtime_ui_widget_keeps_invalid_text_and_multiline_enter() -> Result<()> {
    let mut invalid = WidgetPanel::new(5)?;
    invalid.click("Settings");
    invalid.replace_text("Café");
    invalid.press(egui::Key::Enter);
    assert_eq!(invalid.saved().text, "Settings");
    let draft = invalid.editor.ui_authoring.draft.as_ref().unwrap();
    assert_eq!(draft.value.text, "Café");
    assert!(draft.error.as_deref().unwrap().contains("ASCII"));
    assert!(!invalid.editor.finish_ui_widget_input(&invalid.context));
    assert!(!invalid.editor.finish_ui_widget_input(&invalid.context));
    assert_eq!(
        invalid
            .editor
            .ui_authoring
            .draft
            .as_ref()
            .unwrap()
            .value
            .text,
        "Café"
    );
    assert!(!invalid.editor.session.can_undo());
    invalid.click("Café");
    invalid.replace_text("Options");
    invalid.press(egui::Key::Enter);
    assert_eq!(invalid.saved().text, "Options");
    assert!(
        invalid
            .editor
            .ui_authoring
            .draft
            .as_ref()
            .unwrap()
            .error
            .is_none()
    );

    let mut multiline = WidgetPanel::new(3)?;
    multiline.click("Signal Workshop");
    multiline.replace_text("First");
    multiline.press(egui::Key::Enter);
    multiline.draw(vec![egui::Event::Text("Second".into())]);
    multiline.draw(vec![
        key(egui::Key::Enter, egui::Modifiers::SHIFT, true),
        egui::Event::Text("Third".into()),
    ]);
    assert_eq!(multiline.saved().text, "Signal Workshop");
    assert!(!multiline.editor.session.can_undo());
    multiline.draw(vec![key(egui::Key::Enter, egui::Modifiers::COMMAND, true)]);
    assert_eq!(multiline.saved().text, "First\nSecond\nThird");
    multiline.undo()?;
    assert_eq!(multiline.saved().text, "Signal Workshop");
    assert!(!multiline.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_widget_applies_numeric_drag_once_on_release() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    assert_eq!(panel.saved().layout.size, Some([0.0, 34.0]));
    panel.click("Settings");
    panel.replace_text("Options");
    let start = panel.position("34");
    panel.draw(vec![egui::Event::PointerMoved(start), primary(start, true)]);
    let moved = start + egui::vec2(20.0, 0.0);
    panel.draw(vec![egui::Event::PointerMoved(moved)]);
    let end = moved + egui::vec2(20.0, 0.0);
    panel.draw(vec![egui::Event::PointerMoved(end)]);
    assert_eq!(panel.saved().layout.size, Some([0.0, 34.0]));
    assert_eq!(panel.saved().text, "Settings");
    assert!(!panel.editor.session.can_undo());
    panel.draw(vec![primary(end, false)]);
    assert!(panel.saved().layout.size.unwrap()[1] > 34.0);
    assert_eq!(panel.saved().text, "Options");
    panel.undo()?;
    assert_eq!(panel.saved().layout.size, Some([0.0, 34.0]));
    assert_eq!(panel.saved().text, "Settings");
    assert!(!panel.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_widget_applies_before_hierarchy_changes_selection() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.hierarchy = true;
    panel.click("Settings");
    panel.replace_text("Options");
    assert_eq!(panel.saved().text, "Settings");
    assert_eq!(
        panel.editor.ui_authoring.draft.as_ref().unwrap().value.text,
        "Options"
    );
    panel.click("Quit game");
    assert_eq!(panel.saved().text, "Options");
    assert_eq!(
        panel
            .editor
            .selected_ui_widget()
            .map(|selected| selected.widget),
        Some(6)
    );
    panel.undo()?;
    assert_eq!(panel.saved().text, "Settings");
    assert!(!panel.editor.session.can_undo());
    Ok(())
}
