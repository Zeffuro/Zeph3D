use std::path::Path;

use anyhow::Result;
use zeph_render::editing::EditSession;

use super::*;

mod numbered;

const SCENE: &str = "entity-workshop";

#[derive(Default)]
struct Harness {
    context: egui::Context,
    browser: EntityEditor,
    scene_settings_requested: bool,
    catalog_choice: Option<(Preset, Option<String>)>,
    save_prefab_root: Option<String>,
    pane_size: Option<egui::Vec2>,
}

impl Harness {
    fn draw(
        &mut self,
        scene: &EntityScene,
        events: Vec<egui::Event>,
    ) -> (Option<EditCommand>, egui::FullOutput) {
        let mut command = None;
        self.catalog_choice = None;
        self.save_prefab_root = None;
        let pane_size = self.pane_size;
        let modifiers = events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::Key { modifiers, .. }
                | egui::Event::PointerButton { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let result = self.context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(350.0, 480.0),
                )),
                modifiers,
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut draw = |ui: &mut egui::Ui| {
                        command = match self.browser.browser(ui, SCENE, scene, Default::default()) {
                            Some(HierarchyAction::Edit(edit)) => Some(*edit),
                            Some(HierarchyAction::Create(preset, parent)) => {
                                self.catalog_choice = Some((preset, parent));
                                None
                            }
                            Some(HierarchyAction::SceneSettings) => {
                                self.scene_settings_requested = true;
                                None
                            }
                            Some(HierarchyAction::SavePrefab(root)) => {
                                self.save_prefab_root = Some(root);
                                None
                            }
                            Some(HierarchyAction::SelectionChanged) | None => None,
                            Some(_) => panic!("unexpected clipboard action"),
                        };
                    };
                    if let Some(size) = pane_size {
                        let pane = egui::Rect::from_min_size(ui.cursor().min, size);
                        ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                            ui.set_clip_rect(ui.clip_rect().intersect(pane));
                            draw(ui);
                        });
                    } else {
                        draw(ui);
                    }
                });
            },
        );
        (command, result)
    }

    fn click(&mut self, scene: &EntityScene, point: egui::Pos2) -> Option<EditCommand> {
        assert!(
            self.draw(
                scene,
                vec![egui::Event::PointerMoved(point), button(point, true)]
            )
            .0
            .is_none()
        );
        self.draw(scene, vec![button(point, false)]).0
    }

    fn drag(
        &mut self,
        scene: &EntityScene,
        origin: egui::Pos2,
        target: egui::Pos2,
    ) -> Option<EditCommand> {
        self.drag_with_release(scene, origin, target, egui::Modifiers::NONE)
    }

    fn drag_with_release(
        &mut self,
        scene: &EntityScene,
        origin: egui::Pos2,
        target: egui::Pos2,
        modifiers: egui::Modifiers,
    ) -> Option<EditCommand> {
        assert!(
            self.draw(
                scene,
                vec![egui::Event::PointerMoved(origin), button(origin, true)]
            )
            .0
            .is_none()
        );
        assert!(
            self.draw(scene, vec![egui::Event::PointerMoved(target)])
                .0
                .is_none()
        );
        self.draw(scene, vec![button_with_modifiers(target, false, modifiers)])
            .0
    }
}

fn workshop() -> Result<EditSession> {
    EditSession::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))
}

fn entity_scene(session: &EditSession) -> &EntityScene {
    session
        .inspect_scene(SCENE)
        .unwrap()
        .scene
        .entities()
        .unwrap()
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    button_with_modifiers(pos, pressed, egui::Modifiers::NONE)
}

fn button_with_modifiers(
    pos: egui::Pos2,
    pressed: bool,
    modifiers: egui::Modifiers,
) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    }
}

fn key(key: egui::Key) -> egui::Event {
    key_with_modifiers(key, egui::Modifiers::NONE)
}

fn key_with_modifiers(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn location(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| text_position(&shape.shape, label))
        .unwrap_or_else(|| panic!("missing hierarchy row {label:?}"))
}

#[test]
fn short_hierarchy_keeps_filter_rows_and_actions_reachable() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    let mut gui = Harness {
        pane_size: Some(egui::vec2(100.0, 68.0)),
        ..Default::default()
    };
    gui.browser.refresh(SCENE, Some(scene), Some("assembly"));
    let (_, output) = gui.draw(scene, vec![]);
    let filter = location(&output, "Filter");
    let first = location(&output, "Assembly");
    assert!(first.y > filter.y && first.y < 76.0);
    let actions = location(&output, "…");
    assert!(
        (actions.y - filter.y).abs() < 10.0 && actions.x > filter.x,
        "filter {filter:?}, actions {actions:?}, first row {first:?}"
    );

    gui.click(scene, filter);
    gui.draw(scene, vec![key(egui::Key::Tab)]);
    gui.draw(scene, vec![key(egui::Key::Enter)]);
    let (_, menu) = gui.draw(scene, vec![]);
    location(&menu, "Scene Settings");
    gui.draw(scene, vec![key(egui::Key::Escape)]);
    gui.draw(
        scene,
        vec![key_with_modifiers(egui::Key::Tab, egui::Modifiers::SHIFT)],
    );
    gui.draw(scene, vec![egui::Event::Text("right marker".into())]);
    assert!(gui.browser.tree.row_index("right-marker").is_some());
    assert!(gui.browser.tree.row_index("beacon").is_none());
    gui.browser.tree.filter_mut().clear();
    gui.browser.tree.rebuild_rows();

    gui.click(scene, actions);
    let (_, menu) = gui.draw(scene, vec![]);
    location(&menu, "Scene Settings");
    gui.click(scene, filter);
    gui.draw(scene, vec![egui::Event::Text("beacon".into())]);
    assert!(gui.browser.tree.row_index("beacon").is_some());
    assert!(gui.browser.tree.row_index("right-marker").is_none());
    gui.browser.tree.filter_mut().clear();
    gui.browser.tree.rebuild_rows();

    gui.click(scene, actions);
    let (_, menu) = gui.draw(scene, vec![]);
    gui.click(scene, location(&menu, "Collapse all"));
    assert!(gui.browser.tree.rows().iter().all(|row| row.depth == 0));
    gui.click(scene, actions);
    let (_, menu) = gui.draw(scene, vec![]);
    gui.click(scene, location(&menu, "Add child…"));
    let (_, catalog) = gui.draw(scene, vec![]);
    gui.click(scene, location(&catalog, "Back"));
    let (_, menu) = gui.draw(scene, vec![]);
    assert!(gui.catalog_choice.is_none());
    gui.click(scene, location(&menu, "Add child…"));
    let (_, catalog) = gui.draw(scene, vec![]);
    gui.click(scene, location(&catalog, "Cube"));
    assert_eq!(
        gui.catalog_choice,
        Some((Preset::Cube, Some("assembly".into())))
    );
    assert_eq!(gui.browser.selected(), Some("assembly"));
    assert!(!session.can_undo());

    let (_, output) = gui.draw(scene, vec![]);
    gui.click(scene, location(&output, "Assembly"));
    gui.draw(
        scene,
        vec![key_with_modifiers(egui::Key::F10, egui::Modifiers::SHIFT)],
    );
    assert!(egui::Popup::is_any_open(&gui.context));
    gui.draw(scene, vec![key(egui::Key::Escape)]);
    assert!(!egui::Popup::is_any_open(&gui.context));
    assert_eq!(gui.browser.selected(), Some("assembly"));
    gui.draw(
        scene,
        vec![key_with_modifiers(egui::Key::F10, egui::Modifiers::SHIFT)],
    );
    let tree_focus = gui.browser.hierarchy_focus.expect("Hierarchy focus target");
    gui.context
        .memory_mut(|memory| memory.request_focus(tree_focus));
    gui.draw(scene, vec![key(egui::Key::Escape)]);
    assert!(!egui::Popup::is_any_open(&gui.context));
    assert_eq!(gui.browser.selected(), Some("assembly"));
    gui.draw(
        scene,
        vec![key_with_modifiers(egui::Key::F10, egui::Modifiers::SHIFT)],
    );
    let (_, menu) = gui.draw(scene, vec![]);
    let edit = gui.click(scene, location(&menu, "Hide in Scene"));
    assert!(
        matches!(edit, Some(EditCommand::SetEntityEditorState { entity, state, .. })
        if entity == "assembly" && state.hidden && !state.locked)
    );
    let tail = gui.browser.tree.rows().last().expect("last row").node;
    let tail_id = gui.browser.tree.id(tail).to_owned();
    let tail_name = gui.browser.tree.name(tail).to_owned();
    gui.draw(scene, vec![key(egui::Key::End)]);
    assert_eq!(gui.browser.selected(), Some(tail_id.as_str()));
    let (_, output) = gui.draw(scene, vec![]);
    assert!(location(&output, &tail_name).y < 76.0);
    Ok(())
}

fn state_control(output: &egui::FullOutput, name: &str, lock: bool) -> egui::Pos2 {
    let row = location(output, name);
    output
        .shapes
        .iter()
        .find_map(|shape| {
            let center = match &shape.shape {
                egui::Shape::Ellipse(ellipse) if !lock => ellipse.center,
                egui::Shape::Rect(rect) if lock && rect.rect.size() == egui::vec2(10.0, 6.0) => {
                    rect.rect.center()
                }
                _ => return None,
            };
            (center.x > row.x && (center.y - row.y).abs() < 9.0).then_some(center)
        })
        .unwrap_or_else(|| panic!("missing editor state control on {name}"))
}

#[test]
fn right_clicking_hierarchy_background_creates_a_root() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    for populated in [false, true] {
        let mut scene = scene.clone();
        if !populated {
            scene.entities.clear();
        }
        let mut gui = Harness::default();
        gui.draw(&scene, vec![]);
        let point = egui::pos2(95.0, 350.0);
        let input = |pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        gui.draw(&scene, vec![egui::Event::PointerMoved(point), input(true)]);
        gui.draw(&scene, vec![input(false)]);
        let (_, catalog) = gui.draw(&scene, vec![]);
        gui.click(&scene, location(&catalog, "Cube"));
        assert!(matches!(gui.catalog_choice, Some((Preset::Cube, None))));
    }
    Ok(())
}

#[test]
fn saving_a_prefab_from_the_hierarchy_uses_the_clicked_branch() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    gui.click(scene, location(&output, "Beacon"));
    let (_, output) = gui.draw(scene, vec![]);
    let point = location(&output, "Right Marker");
    let input = |pressed| egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    gui.draw(scene, vec![egui::Event::PointerMoved(point), input(true)]);
    gui.draw(scene, vec![input(false)]);
    let (_, menu) = gui.draw(scene, vec![]);
    gui.click(scene, location(&menu, "Save Branch as Prefab…"));
    assert_eq!(gui.save_prefab_root.as_deref(), Some("right-marker"));
    assert_eq!(gui.browser.selected(), Some("beacon"));
    Ok(())
}

#[test]
fn entity_catalog_search_creates_at_the_requested_hierarchy_level() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let root = location(&output, "Add root");
    gui.click(scene, root);
    gui.draw(scene, vec![egui::Event::Text("geometry floor".into())]);
    gui.draw(scene, vec![key(egui::Key::Enter)]);
    assert_eq!(gui.catalog_choice, Some((Preset::Floor, None)));
    let (_, output) = gui.draw(scene, vec![]);
    gui.click(scene, location(&output, "Beacon"));
    assert_eq!(gui.browser.selected(), Some("beacon"));
    let (_, output) = gui.draw(scene, vec![]);
    gui.click(scene, location(&output, "Add child"));
    let (_, output) = gui.draw(scene, vec![egui::Event::Text("luau".into())]);
    gui.click(scene, location(&output, "Luau Scripted Entity"));
    assert_eq!(
        gui.catalog_choice,
        Some((Preset::Scripted, Some("beacon".into())))
    );
    let (_, output) = gui.draw(scene, vec![]);
    let point = location(&output, "Right Marker");
    let input = |pressed| egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    gui.draw(scene, vec![egui::Event::PointerMoved(point), input(true)]);
    gui.draw(scene, vec![input(false)]);
    let (_, menu) = gui.draw(scene, vec![]);
    gui.click(scene, location(&menu, "Add child…"));
    let (_, filtered) = gui.draw(scene, vec![egui::Event::Text("geometry wall".into())]);
    location(&filtered, "Wall");
    gui.draw(scene, vec![key(egui::Key::Enter)]);
    assert_eq!(
        gui.catalog_choice,
        Some((Preset::Wall, Some("right-marker".into())))
    );
    assert_eq!(gui.browser.selected(), Some("beacon"));
    Ok(())
}

#[test]
fn pointer_release_paints_the_committed_selection() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let beacon = location(&output, "Beacon");
    let left_marker = location(&output, "Left Marker");
    let right_marker = location(&output, "Right Marker");
    assert!(gui.click(scene, beacon).is_none());
    let release = |gui: &mut Harness, point, modifiers| {
        gui.draw(
            scene,
            vec![
                egui::Event::PointerMoved(point),
                button_with_modifiers(point, true, modifiers),
            ],
        );
        let (command, output) =
            gui.draw(scene, vec![button_with_modifiers(point, false, modifiers)]);
        assert!(command.is_none());
        output
    };
    let selection_fill = gui.context.global_style().visuals.selection.bg_fill;
    let accent = gui.context.global_style().visuals.hyperlink_color;
    let visual_state = |output: &egui::FullOutput, label| {
        let text = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text),
                _ => None,
            })
            .expect("visible row text");
        let filled = output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Rect(rect)
                if rect.fill == selection_fill && rect.rect.contains(text.pos))
        });
        (text.fallback_color == accent, filled)
    };

    let output = release(&mut gui, left_marker, egui::Modifiers::NONE);
    assert_eq!(gui.browser.selected(), Some("left-marker"));
    assert_eq!(visual_state(&output, "Beacon"), (false, false));
    assert_eq!(visual_state(&output, "Left Marker"), (true, true));

    let output = release(&mut gui, beacon, egui::Modifiers::COMMAND);
    assert_eq!(gui.browser.selected(), Some("beacon"));
    assert_eq!(visual_state(&output, "Beacon"), (true, true));
    assert_eq!(visual_state(&output, "Left Marker"), (false, true));

    let output = release(&mut gui, right_marker, egui::Modifiers::SHIFT);
    assert_eq!(gui.browser.selected(), Some("right-marker"));
    assert_eq!(visual_state(&output, "Beacon"), (false, true));
    assert_eq!(visual_state(&output, "Left Marker"), (false, true));
    assert_eq!(visual_state(&output, "Right Marker"), (true, true));
    Ok(())
}

#[test]
fn hierarchy_double_click_toggles_a_branch_after_single_click_selects() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let assembly = location(&output, "Assembly");
    let node = gui.browser.tree.index("assembly").unwrap();

    assert!(gui.click(scene, assembly).is_none());
    assert_eq!(gui.browser.selected(), Some("assembly"));
    assert!(!gui.browser.tree.is_collapsed(node));
    assert!(gui.click(scene, assembly).is_none());
    assert!(gui.browser.tree.is_collapsed(node));
    assert!(gui.browser.tree.row_index("beacon").is_none());
    assert_eq!(gui.browser.selected(), Some("assembly"));

    for _ in 0..40 {
        gui.draw(scene, vec![]);
    }
    assert!(gui.click(scene, assembly).is_none());
    assert!(gui.click(scene, assembly).is_none());
    assert!(!gui.browser.tree.is_collapsed(node));
    assert!(gui.browser.tree.row_index("beacon").is_some());

    gui.browser.tree.filter_mut().push_str("assembly");
    gui.browser.tree.rebuild_rows();
    let (_, output) = gui.draw(scene, vec![]);
    let filtered = location(&output, "Assembly");
    for _ in 0..40 {
        gui.draw(scene, vec![]);
    }
    assert!(gui.click(scene, filtered).is_none());
    assert!(gui.click(scene, filtered).is_none());
    assert!(!gui.browser.tree.is_collapsed(node));
    Ok(())
}

#[test]
fn hierarchy_bulk_disclosure_preserves_selection_and_filtered_results() -> Result<()> {
    let session = workshop()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    gui.browser.refresh(SCENE, Some(scene), Some("beacon"));
    let (_, output) = gui.draw(scene, vec![]);
    let collapse = location(&output, "Collapse all");
    let expand = location(&output, "Expand all");
    let scene_settings = location(&output, "Scene Settings");
    let initial = gui.browser.tree.row_rebuilds();

    assert!(gui.click(scene, scene_settings).is_none());
    assert!(gui.scene_settings_requested);
    assert_eq!(gui.browser.selected(), Some("beacon"));
    assert!(gui.click(scene, collapse).is_none());
    assert_eq!(gui.browser.tree.row_rebuilds(), initial + 1);
    assert!(gui.browser.tree.rows().iter().all(|row| row.depth == 0));
    assert_eq!(gui.browser.selected(), Some("beacon"));
    assert!(gui.click(scene, collapse).is_none());
    assert_eq!(gui.browser.tree.row_rebuilds(), initial + 1);

    gui.browser.tree.filter_mut().push_str("beacon");
    gui.browser.tree.rebuild_rows();
    gui.draw(scene, vec![]);
    assert!(gui.browser.tree.row_index("beacon").is_some());
    assert!(gui.click(scene, expand).is_none());
    gui.browser.tree.filter_mut().clear();
    gui.browser.tree.rebuild_rows();
    gui.draw(scene, vec![]);
    assert!(gui.browser.tree.row_index("beacon").is_none());

    assert!(gui.click(scene, expand).is_none());
    assert!(gui.browser.tree.row_index("beacon").is_some());
    assert!(
        gui.browser
            .tree
            .rows()
            .iter()
            .all(|row| !gui.browser.tree.is_collapsed(row.node))
    );
    assert_eq!(gui.browser.selected(), Some("beacon"));
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn visibility_and_lock_controls_preserve_hierarchy_selection_rules() -> Result<()> {
    let mut session = workshop()?;
    let mut gui = Harness::default();
    let (_, output) = gui.draw(entity_scene(&session), vec![]);
    let initial_rebuilds = gui.browser.tree.row_rebuilds();
    let hide = gui
        .click(
            entity_scene(&session),
            state_control(&output, "Assembly", false),
        )
        .expect("clicking the assembly eye hides its subtree");
    session.execute(hide)?;
    let scene = entity_scene(&session);
    gui.browser.refresh(SCENE, Some(scene), None);
    assert!(gui.browser.is_hidden("assembly"));
    assert!(gui.browser.is_hidden("beacon"));
    assert!(gui.browser.is_hidden("left-marker"));
    assert!(!gui.browser.is_hidden("right-marker"));
    assert!(!scene.editor_state("beacon").hidden);

    let (_, output) = gui.draw(scene, vec![]);
    let beacon = location(&output, "Beacon");
    let right = location(&output, "Right Marker");
    assert!(gui.click(scene, beacon).is_none());
    assert_eq!(gui.browser.selected(), Some("beacon"));
    let beacon_lock = state_control(&output, "Beacon", true);
    let lock = gui
        .click(scene, beacon_lock)
        .expect("clicking the lock locks Beacon");
    session.execute(lock)?;
    let scene = entity_scene(&session);
    gui.browser.refresh(SCENE, Some(scene), Some("beacon"));
    assert_eq!(gui.browser.selected(), None);
    assert!(
        !gui.browser
            .select_entity(SCENE, scene, Some("beacon"), true)
    );
    assert!(gui.click(scene, beacon).is_none());
    assert_eq!(gui.browser.selected(), None);
    assert!(gui.drag(scene, beacon, right).is_none());

    assert!(gui.click(scene, location(&output, "Assembly")).is_none());
    gui.draw(
        scene,
        vec![key_with_modifiers(
            egui::Key::ArrowDown,
            egui::Modifiers::SHIFT,
        )],
    );
    assert_eq!(gui.browser.selected(), Some("left-marker"));
    assert_eq!(
        gui.browser.selected_ids().collect::<Vec<_>>(),
        ["assembly", "left-marker"]
    );

    let unlock = gui
        .click(scene, beacon_lock)
        .expect("a locked row can unlock itself");
    session.execute(unlock)?;
    let scene = entity_scene(&session);
    gui.browser.refresh(SCENE, Some(scene), None);
    assert!(
        gui.browser
            .select_entity(SCENE, scene, Some("beacon"), false)
    );
    assert!(gui.browser.is_hidden("beacon"));
    let (_, output) = gui.draw(scene, vec![]);
    session.execute(
        gui.click(scene, state_control(&output, "Assembly", false))
            .expect("show assembly"),
    )?;
    gui.browser
        .refresh(SCENE, Some(entity_scene(&session)), None);
    assert!(!gui.browser.is_hidden("beacon"));
    assert_eq!(gui.browser.selected(), Some("beacon"));
    assert_eq!(gui.browser.tree.row_rebuilds(), initial_rebuilds);
    Ok(())
}

#[test]
fn inline_rename_commits_once_and_escape_preserves_the_document() -> Result<()> {
    let mut session = workshop()?;
    let initial = session.manifest_json()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let at = location(&output, "Beacon");
    gui.draw(scene, vec![egui::Event::PointerMoved(at), button(at, true)]);
    gui.draw(scene, vec![button(at, false)]);
    assert_eq!(gui.browser.selected(), Some("beacon"));
    assert!(gui.browser.rename_focused_row(&gui.context));
    assert!(gui.draw(scene, vec![]).0.is_none());
    assert!(
        gui.draw(scene, vec![egui::Event::Text("Discarded".into())])
            .0
            .is_none()
    );
    assert!(gui.draw(scene, vec![key(egui::Key::Escape)]).0.is_none());
    assert!(gui.browser.rename.is_none());
    assert_eq!(session.manifest_json()?, initial);

    assert!(gui.browser.rename_focused_row(&gui.context));
    assert!(gui.draw(scene, vec![]).0.is_none());
    assert!(
        gui.draw(scene, vec![egui::Event::Text("Signal Lamp".into())])
            .0
            .is_none()
    );
    let Some(command @ EditCommand::RenameEntity { .. }) =
        gui.draw(scene, vec![key(egui::Key::Enter)]).0
    else {
        panic!("Enter did not commit inline rename");
    };
    session.execute(command)?;
    let scene = entity_scene(&session);
    assert_eq!(
        scene
            .entities
            .iter()
            .find(|row| row.id == "beacon")
            .unwrap()
            .name,
        "Signal Lamp"
    );
    gui.browser.refresh(SCENE, Some(scene), None);
    assert!(gui.draw(scene, vec![]).0.is_none());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn coalesced_press_and_motion_keep_the_original_drag_source() -> Result<()> {
    for combined in [true, false] {
        let mut session = workshop()?;
        let scene = entity_scene(&session);
        let mut gui = Harness::default();
        let (_, output) = gui.draw(scene, vec![]);
        let beacon = location(&output, "Beacon");
        let marker = location(&output, "Left Marker");
        let mut events = vec![
            egui::Event::PointerMoved(beacon),
            button(beacon, true),
            egui::Event::PointerMoved(marker),
        ];
        if !combined {
            assert!(gui.draw(scene, std::mem::take(&mut events)).0.is_none());
        }
        let mode = if combined {
            events.push(button_with_modifiers(marker, false, egui::Modifiers::ALT));
            ReparentMode::KeepLocal
        } else {
            events.push(button(marker, false));
            ReparentMode::KeepWorld
        };
        let local = scene.entities[1].transform;
        let world = scene.world_transforms("beacon")?.unwrap().world;
        let command = gui
            .draw(scene, events)
            .0
            .expect("coalesced pointer events must reparent the pressed row");
        assert!(
            matches!(&command, EditCommand::ReparentEntity { mode: actual, .. } if *actual == mode)
        );
        session.execute(command)?;
        let scene = entity_scene(&session);
        assert_eq!(scene.entities[1].id, "beacon");
        assert_eq!(scene.entities[1].parent.as_deref(), Some("left-marker"));
        let new_world = scene.world_transforms("beacon")?.unwrap().world;
        if mode == ReparentMode::KeepLocal {
            assert_eq!(scene.entities[1].transform, local);
            assert!(!new_world.abs_diff_eq(world, 1e-5));
        } else {
            assert_ne!(scene.entities[1].transform, local);
            assert!(new_world.abs_diff_eq(world, 1e-5));
        }
    }
    Ok(())
}

#[test]
fn invalid_or_stale_drag_leaves_hierarchy_unchanged() -> Result<()> {
    let mut session = workshop()?;
    let initial = session.manifest_json()?;
    let scene = entity_scene(&session);
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let assembly = location(&output, "Assembly");
    let beacon = location(&output, "Beacon");
    let rows_built = gui.browser.tree.row_rebuilds();
    assert!(gui.drag(scene, assembly, beacon).is_none());
    assert_eq!(gui.browser.tree.row_rebuilds(), rows_built);
    let (_, output) = gui.draw(scene, vec![]);
    location(
        &output,
        "An entity cannot be parented to itself or its descendants.",
    );
    let assembly = location(&output, "Assembly");
    let beacon = location(&output, "Beacon");
    assert!(gui.drag(scene, beacon, assembly).is_none());
    let (_, output) = gui.draw(scene, vec![]);
    location(&output, "The entity already has this parent.");
    let beacon = location(&output, "Beacon");
    let marker = location(&output, "Left Marker");

    gui.draw(
        scene,
        vec![egui::Event::PointerMoved(beacon), button(beacon, true)],
    );
    gui.draw(scene, vec![egui::Event::PointerMoved(marker)]);
    gui.draw(scene, vec![key(egui::Key::Escape)]);
    assert!(gui.draw(scene, vec![button(marker, false)]).0.is_none());

    session.execute(EditCommand::RenameEntity {
        scene: SCENE.to_owned(),
        entity: "beacon".to_owned(),
        name: "Changed while dragging".to_owned(),
    })?;
    let scene = entity_scene(&session);
    gui.browser.refresh(SCENE, Some(scene), None);
    let (_, output) = gui.draw(scene, vec![]);
    let beacon = location(&output, "Changed while dragging");
    gui.draw(
        scene,
        vec![egui::Event::PointerMoved(beacon), button(beacon, true)],
    );
    gui.draw(scene, vec![egui::Event::PointerMoved(marker)]);
    assert!(gui.browser.hierarchy_drag.is_some());
    session.execute(EditCommand::Undo {})?;
    let scene = entity_scene(&session);
    gui.browser.refresh(SCENE, Some(scene), None);
    assert!(gui.draw(scene, vec![button(marker, false)]).0.is_none());
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.can_undo());
    assert!(session.can_redo());
    Ok(())
}

#[test]
fn invalid_keep_world_drop_preserves_history_and_alt_drop_can_proceed() -> Result<()> {
    let mut session = workshop()?;
    let scene = entity_scene(&session);
    let mut destination = scene.entities[2].transform;
    destination.scale = [0.32, 0.32, 0.64];
    session.execute(EditCommand::SetEntityTransform {
        scene: SCENE.to_owned(),
        entity: "left-marker".to_owned(),
        transform: destination,
    })?;
    let initial = session.manifest_json()?;
    let revision = session.revision();
    let scene = entity_scene(&session);
    let local = scene.entities[1].transform;
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let beacon = location(&output, "Beacon");
    let marker = location(&output, "Left Marker");
    let command = gui
        .drag(scene, beacon, marker)
        .expect("structurally valid drop");
    let error = session.execute(command).unwrap_err();
    assert!(format!("{error:#}").contains("shear"), "{error:#}");
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, initial);

    let scene = entity_scene(&session);
    let command = gui
        .drag_with_release(scene, beacon, marker, egui::Modifiers::ALT)
        .expect("Alt selects Keep Local");
    session.execute(command)?;
    let scene = entity_scene(&session);
    assert_eq!(scene.entities[1].parent.as_deref(), Some("left-marker"));
    assert_eq!(scene.entities[1].transform, local);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    Ok(())
}

#[test]
fn default_row_and_root_drops_keep_world_pose_and_commit_one_edit_each() -> Result<()> {
    let mut session = workshop()?;
    let initial = session.manifest_json()?;
    let scene = entity_scene(&session);
    let world = scene.world_transforms("beacon")?.unwrap().world;
    let order: Vec<_> = scene.entities.iter().map(|row| row.id.clone()).collect();
    let mut gui = Harness::default();
    let (_, output) = gui.draw(scene, vec![]);
    let beacon = location(&output, "Beacon");
    let marker = location(&output, "Left Marker");
    let command = gui
        .drag(scene, beacon, marker)
        .expect("valid drop must reparent");
    session.execute(command)?;
    let parented = session.manifest_json()?;
    let scene = entity_scene(&session);
    assert_eq!(scene.entities[1].parent.as_deref(), Some("left-marker"));
    assert!(
        scene
            .world_transforms("beacon")?
            .unwrap()
            .world
            .abs_diff_eq(world, 1e-5)
    );
    gui.browser.refresh(SCENE, Some(scene), None);
    let (_, output) = gui.draw(scene, vec![]);
    let beacon = location(&output, "Beacon");
    let root = location(&output, "Add root");
    session.execute(
        gui.drag(scene, beacon, root)
            .expect("drop onto the root toolbar button must unparent"),
    )?;
    let root = session.manifest_json()?;
    let scene = entity_scene(&session);
    assert!(scene.entities[1].parent.is_none());
    assert!(
        scene
            .world_transforms("beacon")?
            .unwrap()
            .world
            .abs_diff_eq(world, 1e-5)
    );
    assert!(scene.entities.iter().map(|row| &row.id).eq(&order));
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, parented);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.can_undo());
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, parented);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, root);
    assert!(!session.can_redo());
    Ok(())
}
