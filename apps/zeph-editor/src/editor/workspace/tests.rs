use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use egui_dock::{DockState, NodeIndex};

#[derive(Default)]
struct TestTabs(TabButtons);

#[test]
fn menubar_keeps_direct_actions_open_and_dismisses_window_actions() {
    fn location(output: &egui::FullOutput, label: &str) -> Pos2 {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing menu item {label}"))
    }

    let ctx = egui::Context::default();
    let mut toggled = false;
    let mut opened_dialog = false;
    let group = std::cell::Cell::new(None);
    let mut frame = |events| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 360.0))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    group.set(Some(ui.make_persistent_id("main-menus")));
                    main_menu(ui, "View", |ui| {
                        ui.checkbox(&mut toggled, "Construction grid");
                        ui.menu_button("Camera", |ui| {
                            if ui.button("Camera settings…").clicked() {
                                opened_dialog = true;
                                ui.close();
                            }
                        });
                    });
                });
            },
        )
    };
    let click = |frame: &mut dyn FnMut(Vec<Event>) -> egui::FullOutput, pos| {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        frame(vec![button(false)]);
        frame(vec![])
    };
    let open =
        |ctx: &egui::Context| egui::Popup::is_id_open(ctx, group.get().unwrap().with("View"));

    let output = frame(vec![]);
    let output = click(&mut frame, location(&output, "View"));
    let output = click(&mut frame, location(&output, "Construction grid"));
    assert!(open(&ctx));

    frame(vec![Event::PointerMoved(location(&output, "Camera"))]);
    let output = frame(vec![]);
    click(&mut frame, location(&output, "Camera settings…"));
    assert!(!open(&ctx));
    assert!(toggled);
    assert!(opened_dialog);
}

impl TabViewer for TestTabs {
    type Tab = Panel;

    fn id(&mut self, panel: &mut Panel) -> egui::Id {
        egui::Id::new(*panel)
    }

    fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
        panel.label().into()
    }

    fn on_tab_button(&mut self, panel: &mut Panel, response: &egui::Response) {
        self.0.record(*panel, panel.label(), response);
    }

    fn ui(&mut self, _ui: &mut egui::Ui, _panel: &mut Panel) {}

    fn allowed_in_windows(&self, _panel: &mut Panel) -> bool {
        false
    }
}

#[test]
fn inspector_scrollbar_appears_and_disappears_on_the_next_pass() {
    let context = egui::Context::default();
    context.global_style_mut(|style| {
        style.animation_time = 0.2;
        style.spacing.scroll.floating = false;
    });
    let bar_width = context.global_style().spacing.scroll.allocated_width();
    let mut time = 0.0;
    let mut frame = |content_height| {
        time += 1.0 / 60.0;
        let mut width = 0.0;
        let _ = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(240.0, 160.0))),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                let scroll = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.allocate_space(vec2(30.0, content_height));
                    });
                width = scroll.inner_rect.width();
                settle_inspector_scrollbar(ui.ctx(), &scroll);
            },
        );
        width
    };

    let unobstructed_width = frame(40.0);
    frame(480.0);
    assert_eq!(frame(480.0), unobstructed_width - bar_width);
    frame(40.0);
    assert_eq!(frame(40.0), unobstructed_width);
}

#[test]
fn short_inspector_wheel_steps_keep_adjacent_fields_in_reach() {
    fn scroll_by_two_lines(height: f32) -> f32 {
        let context = egui::Context::default();
        let pointer = Pos2::new(16.0, 16.0);
        let mut offset = 0.0;
        for frame in 0..45 {
            let mut events = vec![Event::PointerMoved(pointer)];
            if frame == 2 {
                events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: vec2(0.0, -2.0),
                    modifiers: Modifiers::default(),
                    phase: egui::TouchPhase::Move,
                });
            }
            let _ = context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(100.0, height))),
                    time: Some(frame as f64 / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let scroll = inspector_scroll(ui, ui.available_height()).show(ui, |ui| {
                        ui.allocate_space(vec2(32.0, 640.0));
                    });
                    offset = scroll.state.offset.y;
                },
            );
        }
        offset
    }

    for height in [30.0, 38.0, 90.0] {
        let short = scroll_by_two_lines(height);
        assert!(
            short > 0.0 && short <= height - 17.5,
            "Scrolled by {short} points at {height}"
        );
    }
    let full = scroll_by_two_lines(240.0);
    assert!((full - 80.0).abs() < 0.5, "Scrolled by {full} points");
}

mod divider_edits;
mod divider_release;

#[test]
fn dock_tab_pointer_drop_joins_an_existing_group() {
    let context = egui::Context::default();
    let mut docks = DockState::new(vec![Panel::Project]);
    docks
        .main_surface_mut()
        .split_below(NodeIndex::root(), 0.5, vec![Panel::Hierarchy]);
    let mut history = Default::default();
    let mut time = 0.0;
    let mut frame = |docks: &mut DockState<Panel>, events| {
        time += 1.0 / 30.0;
        let _ = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 720.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut tabs = TestTabs::default();
                    DockArea::new(docks)
                        .id(egui::Id::new("editor-docks"))
                        .show_inside(ui, &mut tabs);
                    tabs.0.settle(ui.ctx(), docks, &mut history);
                });
            },
        );
    };
    frame(&mut docks, vec![]);
    let project = docks.find_tab(&Panel::Project).unwrap().node_path().node;
    let hierarchy = docks.find_tab(&Panel::Hierarchy).unwrap().node_path().node;
    let first = docks.main_surface()[hierarchy].rect().unwrap().min + vec2(28.0, 12.0);
    let target = docks.main_surface()[project].rect().unwrap().min + vec2(120.0, 12.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(&mut docks, vec![Event::PointerMoved(first)]);
    frame(&mut docks, vec![button(first, true)]);
    frame(
        &mut docks,
        vec![Event::PointerMoved(first + vec2(25.0, 0.0))],
    );
    frame(&mut docks, vec![Event::PointerMoved(target)]);
    frame(&mut docks, vec![]);
    frame(&mut docks, vec![button(target, false)]);
    frame(&mut docks, vec![]);

    let project = docks.find_tab(&Panel::Project).unwrap().node_path();
    let hierarchy = docks.find_tab(&Panel::Hierarchy).unwrap().node_path();
    assert_eq!(project, hierarchy);
}

fn sidebar() -> Layout {
    let dir = tempfile::tempdir().unwrap();
    let (mut layout, error) = Layout::load(dir.path());
    assert!(error.is_none());
    layout.docks = DockState::new(vec![Panel::Assets, Panel::Project, Panel::Prefabs]);
    layout
}

fn dock_frame(
    ctx: &egui::Context,
    layout: &mut Layout,
    width: f32,
    events: Vec<Event>,
) -> (TestTabs, egui::FullOutput) {
    let mut tabs = TestTabs::default();
    let output = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 120.0))),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    DockArea::new(&mut layout.docks)
                        .id(egui::Id::new("editor-docks"))
                        .show_leaf_close_all_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .show_inside(ui, &mut tabs);
                    tabs.0
                        .settle(ui.ctx(), &mut layout.docks, &mut layout.tab_history);
                });
        },
    );
    (tabs, output)
}

fn assert_revealed(tabs: &TestTabs, panel: Panel, width: f32) {
    let rect = tabs.0.button(panel).rect;
    assert!(
        rect.left() >= -0.5 && rect.right() <= width + 0.5,
        "{panel:?} {rect:?} in {width}"
    );
}

#[test]
fn dock_reveals_restored_and_activated_tabs_without_fighting_manual_scroll() {
    for scale in [1.25, 1.5, 2.0] {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        let _ = ctx.run_ui(RawInput::default(), |_| {});
        let mut layout = sidebar();
        let settle = |layout: &mut Layout, width| {
            dock_frame(&ctx, layout, width, vec![]);
            dock_frame(&ctx, layout, width, vec![]).0
        };
        let select = |layout: &mut Layout, panel| {
            layout.activate_panel(panel).unwrap();
        };
        select(&mut layout, Panel::Project);
        assert_revealed(&settle(&mut layout, 94.0), Panel::Project, 94.0);
        let saved = layout.snapshot().unwrap();
        layout.apply_snapshot(saved.clone()).unwrap();
        assert_revealed(&settle(&mut layout, 94.0), Panel::Project, 94.0);
        assert_eq!(saved, layout.snapshot().unwrap());
        layout.docks.main_surface_mut()[NodeIndex::root()]
            .get_leaf_mut()
            .unwrap()
            .scroll = 0.0;
        assert_revealed(&settle(&mut layout, 94.0), Panel::Assets, 94.0);
        select(&mut layout, Panel::Prefabs);
        assert_revealed(&settle(&mut layout, 94.0), Panel::Prefabs, 94.0);
        select(&mut layout, Panel::Assets);
        assert_revealed(&settle(&mut layout, 94.0), Panel::Assets, 94.0);
        select(&mut layout, Panel::Project);
        assert_revealed(&settle(&mut layout, 320.0), Panel::Project, 320.0);
        assert_revealed(&settle(&mut layout, 94.0), Panel::Project, 94.0);
    }
}

#[test]
fn dock_focus_reveals_a_tab_before_keyboard_activation() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut layout = sidebar();
    let frame = |layout: &mut Layout, events| dock_frame(&ctx, layout, 94.0, events);
    let (tabs, _) = frame(&mut layout, vec![]);
    let scenes = tabs.0.button(Panel::Project);
    scenes.request_focus();
    frame(&mut layout, vec![]);
    let (tabs, before) = frame(&mut layout, vec![]);
    assert_revealed(&tabs, Panel::Project, 94.0);
    let check = |output: egui::FullOutput, expected: &str| {
        let update = output.platform_output.accesskit_update.unwrap();
        let tabs: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Tab)
            .collect();
        assert_eq!(tabs.len(), 3);
        for (_, node) in tabs {
            assert_eq!(node.is_selected(), Some(node.label().unwrap() == expected));
        }
    };
    check(before, "Assets");
    frame(
        &mut layout,
        vec![Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    let (tabs, after) = frame(&mut layout, vec![]);
    assert_revealed(&tabs, Panel::Project, 94.0);
    check(after, "Scenes");
}

#[test]
fn dock_reverse_tab_reveals_the_named_close_button_without_selecting() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut layout = sidebar();
    layout.activate_panel(Panel::Prefabs).unwrap();
    let frame = |layout: &mut Layout, events| dock_frame(&ctx, layout, 94.0, events);
    let (tabs, _) = frame(&mut layout, vec![]);
    tabs.0.button(Panel::Prefabs).request_focus();
    frame(&mut layout, vec![]);
    frame(
        &mut layout,
        vec![Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        }],
    );
    frame(&mut layout, vec![]);
    let (tabs, output) = frame(&mut layout, vec![]);
    let update = output.platform_output.accesskit_update.unwrap();
    let (_, focused) = update
        .nodes
        .iter()
        .find(|(id, _)| *id == update.focus)
        .unwrap();
    assert_eq!(focused.label(), Some("Close Scenes"));
    assert_eq!(focused.role(), egui::accesskit::Role::Button);
    assert_revealed(&tabs, Panel::Project, 94.0);
    assert!(layout.panel_active(Panel::Prefabs));
}
