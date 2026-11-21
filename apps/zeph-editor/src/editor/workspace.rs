use std::path::Path;

use eframe::egui;
use egui_dock::{DockArea, Style, TabViewer};
use zeph_render::editing::EditSession;

use super::{
    Editor, PANEL, VIEWPORT,
    layout::{Layout, Panel},
};

pub(crate) struct EditorApp {
    editor: Editor,
    layout: Layout,
    viewport_focused: bool,
}

impl EditorApp {
    pub fn new(context: &eframe::CreationContext<'_>, session: EditSession, root: &Path) -> Self {
        let mut editor = Editor::new(context, session, root);
        let (layout, error) = Layout::load(root);
        if let Some(error) = error {
            editor.error = Some(format!("Default layout restored: {error:#}"));
        }
        Self {
            editor,
            layout,
            viewport_focused: false,
        }
    }

    fn save_layout(&mut self) {
        match self.layout.save_if_changed() {
            Ok(changed) => {
                self.editor.status = if changed {
                    "Layout saved"
                } else {
                    "Layout unchanged"
                }
                .into();
                self.editor.error = None;
            }
            Err(error) => self.editor.error = Some(format!("Save layout: {error:#}")),
        }
    }
}

impl eframe::App for EditorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut save = false;
        egui::Panel::top("editor-toolbar")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(12))
            .show(ui, |ui| {
                self.editor.toolbar(ui, |ui| {
                    save = panel_controls(ui, &mut self.layout, &mut self.viewport_focused);
                });
            });
        if save {
            self.save_layout();
        }

        let mut tabs = EditorTabs {
            editor: &mut self.editor,
            viewport_drawn: false,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(VIEWPORT))
            .show(ui, |ui| {
                if self.viewport_focused {
                    egui::Frame::new().inner_margin(10).show(ui, |ui| {
                        tabs.viewport_drawn = show_viewport(ui, tabs.editor);
                    });
                } else {
                    let mut style = Style::from_egui(ui.style());
                    style.separator.width = 4.0;
                    style.separator.extra_interact_width = 8.0;
                    style.separator.extra = 95.0;
                    style.separator.color_idle = egui::Color32::from_rgb(37, 45, 59);
                    style.tab.tab_body.inner_margin = egui::Margin::same(9);
                    style.tab.tab_body.bg_fill = PANEL;
                    DockArea::new(&mut self.layout.docks)
                        .id(egui::Id::new("editor-docks"))
                        .style(style)
                        .show_leaf_close_all_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .show_inside(ui, &mut tabs);
                }
            });
        // A visible viewport may have been drawn before another tab applied an edit.
        if tabs.viewport_drawn && tabs.editor.preview_pending {
            ui.ctx().request_repaint();
        }
    }

    fn on_exit(&mut self) {
        if let Err(error) = self.layout.save_if_changed() {
            eprintln!("zeph-editor: save layout: {error:#}");
        }
    }
}

fn panel_controls(ui: &mut egui::Ui, layout: &mut Layout, viewport_focused: &mut bool) -> bool {
    let response = ui.menu_button("Panels", |ui| {
        for panel in Panel::ALL {
            let path = layout.docks.find_tab(&panel);
            if ui.selectable_label(path.is_some(), panel.label()).clicked() {
                if let Some(path) = path {
                    layout.docks.remove_tab(path);
                } else {
                    layout.docks.push_to_focused_leaf(panel);
                }
                *viewport_focused = false;
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Restore default").clicked() {
            layout.reset();
            *viewport_focused = false;
            ui.close();
        }
        let save = ui.button("Save layout").clicked();
        if save {
            ui.close();
        }
        save
    });
    let focus_label = if *viewport_focused {
        "Show panels"
    } else {
        "Focus viewport"
    };
    if ui.button(focus_label).clicked() {
        *viewport_focused = !*viewport_focused;
    }
    response.inner.unwrap_or(false)
}

struct EditorTabs<'a> {
    editor: &'a mut Editor,
    viewport_drawn: bool,
}

impl TabViewer for EditorTabs<'_> {
    type Tab = Panel;

    fn id(&mut self, panel: &mut Panel) -> egui::Id {
        egui::Id::new(*panel)
    }

    fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
        panel.label().into()
    }

    fn allowed_in_windows(&self, _panel: &mut Panel) -> bool {
        false
    }

    fn scroll_bars(&self, _panel: &Panel) -> [bool; 2] {
        [false, false]
    }

    fn ui(&mut self, ui: &mut egui::Ui, panel: &mut Panel) {
        match panel {
            Panel::Viewport => self.viewport_drawn = show_viewport(ui, self.editor),
            Panel::Hierarchy => self.editor.hierarchy(ui),
            Panel::Project => self.editor.project_browser(ui),
            Panel::Inspector => {
                egui::ScrollArea::vertical().show(ui, |ui| self.editor.inspector(ui));
            }
            Panel::Console => {
                egui::ScrollArea::vertical().show(ui, |ui| self.editor.diagnostics(ui));
            }
        }
    }
}

fn show_viewport(ui: &mut egui::Ui, editor: &mut Editor) -> bool {
    let rect = ui.available_rect_before_wrap();
    if !ui.is_rect_visible(rect) || rect.width() < 1.0 || rect.height() < 1.0 {
        return false;
    }
    editor.viewport(ui);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
    use egui_dock::{DockState, NodeIndex};

    struct TestTabs;

    impl TabViewer for TestTabs {
        type Tab = Panel;

        fn id(&mut self, panel: &mut Panel) -> egui::Id {
            egui::Id::new(*panel)
        }

        fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
            panel.label().into()
        }

        fn ui(&mut self, _ui: &mut egui::Ui, _panel: &mut Panel) {}

        fn allowed_in_windows(&self, _panel: &mut Panel) -> bool {
            false
        }
    }

    #[test]
    fn dock_tab_pointer_drop_joins_an_existing_group() {
        let context = egui::Context::default();
        let mut docks = DockState::new(vec![Panel::Project]);
        docks
            .main_surface_mut()
            .split_below(NodeIndex::root(), 0.5, vec![Panel::Hierarchy]);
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
                        DockArea::new(docks)
                            .id(egui::Id::new("editor-docks"))
                            .show_inside(ui, &mut TestTabs);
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
}
