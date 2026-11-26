use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, ensure};
use eframe::egui;
use egui_dock::{DockArea, NodePath, Style, TabViewer};
use zeph_render::editing::EditSession;

use super::{
    Document, Editor,
    actions::{
        APPLY_PLAY_POSITIONS, COPY, CREATE_SCENE, DUPLICATE, FIND, FRAME_SELECTION, PASTE,
        PLAY_PAUSE, PLAY_START, PLAY_STEP, PLAY_STOP, REDO, RENAME, RESTORE_DRAFT, SAVE, SAVE_COPY,
        UNDO, WRITE_DRAFT,
    },
    control::LiveControl,
    exporter::{Action as ExportAction, Exporter},
    layout::{Layout, Panel},
    theme,
};

pub(super) mod documents;
mod exports;
mod recents;
mod scene_run;
pub(in crate::editor) mod tool_windows;
pub(crate) use recents::default_state_directory;
pub(super) use scene_run::SceneRunAction;
use scene_run::SceneRunDialog;
use tool_windows::{Operation as WindowOperation, ToolWindows};

pub(crate) struct EditorApp {
    pub(super) editor: Editor,
    pub(super) layout: Layout,
    pub(super) viewport_focused: bool,
    pub(super) exporter: Exporter,
    pub(super) tool_windows: ToolWindows,
    confirm_close: bool,
    allow_close: bool,
    control: Option<LiveControl>,
    document_dialog: Option<documents::Dialog>,
    recent_projects: recents::RecentProjects,
    close_after_export: bool,
    scene_run_dialog: Option<SceneRunDialog>,
}

impl EditorApp {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        document: Document,
        session: EditSession,
        root: &Path,
        state_directory: Option<PathBuf>,
    ) -> Self {
        Self::from_editor(
            Editor::new(context, document, session, root),
            root,
            state_directory,
        )
    }

    pub(super) fn from_editor(
        mut editor: Editor,
        root: &Path,
        state_directory: Option<PathBuf>,
    ) -> Self {
        let (layout, error) = Layout::load(root);
        if let Some(error) = error {
            editor.error = Some(format!("Default layout restored: {error:#}"));
        }
        let mut app = Self {
            editor,
            layout,
            viewport_focused: false,
            exporter: Exporter::default(),
            tool_windows: ToolWindows::default(),
            confirm_close: false,
            allow_close: false,
            control: None,
            document_dialog: None,
            recent_projects: recents::RecentProjects::load(state_directory),
            close_after_export: false,
            scene_run_dialog: None,
        };
        app.record_recent_project();
        app.sync_extension_panels();
        app
    }

    pub(super) fn sync_extension_panels(&mut self) {
        if !self.editor.extensions.has_panels() {
            self.layout.set_panel_visible(Panel::ExtensionTools, false);
        }
    }

    pub(super) fn ensure_panel_available(&self, panel: Panel) -> Result<()> {
        ensure!(
            panel != Panel::ExtensionTools || self.editor.extensions.has_panels(),
            "No enabled extension panels"
        );
        Ok(())
    }

    pub fn enable_stdio_control(&mut self, ctx: egui::Context) {
        self.control = Some(LiveControl::start(ctx));
    }

    fn profiler_visible(&self) -> bool {
        !self.viewport_focused
            && self.layout.panel_active(Panel::Profiler)
            && self.layout.panel_active(Panel::Viewport)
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
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.editor
            .suspend_play_audio(ctx.input(|input| input.viewport().minimized == Some(true)));
        if let Some(mut control) = self.control.take()
            && control.poll(self, ctx)
        {
            self.control = Some(control);
        }
        self.editor.sync_appearance(ctx);
        self.poll_export(ctx);
        if ctx.input(|input| !input.focused || input.viewport().minimized == Some(true)) {
            self.editor.cancel_inspector_gesture();
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.editor.cancel_gesture();
            if self.exporter.is_busy() {
                self.exporter.cancel();
                self.close_after_export = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if self.editor.session.is_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if ctx.input(|input| input.viewport().minimized == Some(true)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.confirm_close = true;
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.editor.terrain_tools.enabled = false;
        }
        self.editor.assets.poll();
        if self.editor.assets.is_busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        self.editor.validate_game_input_capture(
            ui.ctx(),
            (self.viewport_focused || self.layout.panel_active(Panel::Viewport))
                && self.document_dialog.is_none()
                && !self.confirm_close,
        );
        if let Err(error) = self.editor.drive_play(ui.ctx()) {
            self.editor.fail_play();
            self.editor.error = Some(format!("Play: {error:#}"));
        }
        egui::Panel::top("editor-menu")
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome(ui))
                    .inner_margin(egui::Margin::symmetric(8, 2)),
            )
            .show(ui, |ui| self.menu_bar(ui));
        let show_error = egui::Panel::top("editor-toolbar")
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome(ui))
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let show_error = self.editor.project_header(ui, self.viewport_focused);
                    ui.separator();
                    ui.menu_button("External Run", |ui| self.scene_run_menu(ui));
                    show_error
                })
                .inner
            })
            .inner;
        if show_error {
            self.viewport_focused = false;
            if let Err(error) = self.layout.activate_panel(Panel::Console) {
                self.editor.error = Some(format!("Open Console: {error:#}"));
            }
        }

        let minimized = ui.input(|input| input.viewport().minimized == Some(true));
        if minimized || !self.profiler_visible() {
            self.editor.sync_profiler_visibility(false);
        }
        self.editor
            .profiler
            .note_status(&self.editor.status, self.editor.error.as_deref());
        self.editor.entities.clear_hierarchy_focus();
        let mut tabs = EditorTabs {
            editor: &mut self.editor,
            exporter: &mut self.exporter,
            export_action: None,
            export_starts_allowed: !self.close_after_export && !self.confirm_close,
            viewport_drawn: false,
            inspector_drawn: false,
            profiler_drawn: false,
            scene_opened: false,
            detach: None,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(ui.visuals().extreme_bg_color))
            .show(ui, |ui| {
                if self.viewport_focused {
                    egui::Frame::new()
                        .inner_margin(10)
                        .stroke(egui::Stroke::new(1.0, theme::FOCUS))
                        .show(ui, |ui| {
                            tabs.viewport_drawn = show_viewport(ui, tabs.editor);
                        });
                } else {
                    let mut style = Style::from_egui(ui.style());
                    style.separator.width = theme::SPLITTER_WIDTH;
                    style.separator.extra_interact_width = 8.0;
                    style.separator.extra = 95.0;
                    style.separator.color_idle =
                        ui.visuals().widgets.noninteractive.bg_stroke.color;
                    style.tab.tab_body.inner_margin = egui::Margin::same(theme::DOCK_PADDING);
                    style.tab.tab_body.bg_fill = ui.visuals().panel_fill;
                    DockArea::new(&mut self.layout.docks)
                        .id(egui::Id::new("editor-docks"))
                        .style(style)
                        .show_leaf_close_all_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .show_inside(ui, &mut tabs);
                }
            });
        let viewport_drawn = tabs.viewport_drawn;
        let inspector_drawn = tabs.inspector_drawn;
        let profiler_drawn = tabs.profiler_drawn;
        let scene_opened = tabs.scene_opened;
        let detach = tabs.detach;
        if let Some(action) = tabs.export_action {
            self.dispatch_export_action(action);
        }
        if let Some(panel) = detach
            && let Err(error) = self.tool_window(panel, WindowOperation::Open)
        {
            self.editor.error = Some(format!("{}: {error:#}", panel.label()));
        }
        if scene_opened && !self.layout.panel_active(Panel::Viewport) {
            if let Err(error) = self.layout.activate_panel(Panel::Viewport) {
                self.editor.error = Some(format!("Open viewport: {error:#}"));
            }
            ui.ctx().request_repaint();
        }
        self.sync_extension_panels();
        if !inspector_drawn {
            self.editor.cancel_inspector_gesture();
        }
        if !viewport_drawn {
            self.editor.cancel_viewport_gesture();
            self.editor.navigation.abandon_capture();
            self.editor.release_game_input();
        }
        let visible = self.profiler_visible();
        self.editor
            .sync_profiler_visibility(visible && viewport_drawn && profiler_drawn && !minimized);
        self.editor.poll_profiler(ui.ctx());
        self.show_tool_windows(ui.ctx());
        // Another tab can apply an edit after the viewport was drawn.
        if viewport_drawn && self.editor.preview_pending {
            ui.ctx().request_repaint();
        } else if viewport_drawn && !minimized && self.editor.temporal_refinement > 0 {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        if self.confirm_close {
            self.close_dialog(ui.ctx());
            return;
        }
        if self.document_dialog.is_some() {
            self.show_document_dialog(ui.ctx());
            return;
        }
        if let Some(created) = self.editor.show_new_scene_dialog(ui.ctx()) {
            if created && let Err(error) = self.activate_panel(Panel::Viewport) {
                self.editor.error = Some(format!("Open viewport: {error:#}"));
            }
            return;
        }
        if self.editor.show_save_copy_dialog(ui.ctx()) || self.editor.show_camera_settings(ui.ctx())
        {
            return;
        }
        if self.editor.show_rebind_dialog(ui.ctx()) {
            return;
        }
        if self.editor.show_play_position_dialog(ui.ctx()) {
            return;
        }
        if self.editor.show_demo_conversion(ui.ctx()) {
            return;
        }
        if self.editor.show_component_migration(ui.ctx()) {
            return;
        }
        if self.show_scene_run_dialog(ui.ctx()) {
            return;
        }
        self.editor.handle_shortcut(ui.ctx());
        self.editor.action_palette(ui);
        self.editor.keymap.show(ui.ctx());
        self.dispatch_scene_run_action(ui.ctx());
    }

    fn on_exit(&mut self) {
        if let Err(error) = self.layout.save_if_changed() {
            eprintln!("zeph-editor: save layout: {error:#}");
        }
    }
}

impl EditorApp {
    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            main_menu(ui, "File", |ui| {
                self.editor.action_button(ui, CREATE_SCENE);
                if ui.button("Open project…").clicked() {
                    self.start_document_dialog(documents::Operation::Open);
                    ui.close();
                }
                self.recent_projects_menu(ui);
                ui.separator();
                self.editor.action_button(ui, SAVE);
                if ui.button("Save As…").clicked() {
                    self.start_document_dialog(documents::Operation::SaveAs);
                    ui.close();
                }
                self.editor.action_button(ui, SAVE_COPY);
                self.editor.action_button(ui, super::actions::MIGRATE_COMPONENTS);
                ui.separator();
                self.editor.action_button(ui, WRITE_DRAFT);
                self.editor.action_button(ui, RESTORE_DRAFT);
                ui.separator();
                if ui.button("Export project…").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::Export) {
                        self.editor.error = Some(format!("Open export: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
            });
            main_menu(ui, "Edit", |ui| {
                self.editor.action_button(ui, UNDO);
                self.editor.action_button(ui, REDO);
                ui.separator();
                self.editor.action_button(ui, COPY);
                self.editor.action_button(ui, PASTE);
                self.editor.action_button(ui, RENAME);
                self.editor.action_button(ui, DUPLICATE);
                if ui.button("Keyboard shortcuts").clicked() {
                    self.editor.keymap.open();
                    ui.close();
                }
            });
            main_menu(ui, "View", |ui| {
                if ui
                    .selectable_label(self.viewport_focused, "Focus viewport")
                    .clicked()
                {
                    self.viewport_focused = !self.viewport_focused;
                    ui.close();
                }
                ui.menu_button("Panels", |ui| {
                    for panel in Panel::ALL {
                        if self.ensure_panel_available(panel).is_err() {
                            continue;
                        }
                        if tool_windows::PANELS.contains(&panel) {
                            continue;
                        }
                        let visible = self.layout.panel_visible(panel);
                        if ui.selectable_label(visible, panel.label()).clicked()
                            && let Err(error) = self.set_panel_visible(panel, !visible)
                        {
                            self.editor.error = Some(format!("{}: {error:#}", panel.label()));
                        }
                    }
                });
                if ui.button("Profiler").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::Profiler) {
                        self.editor.error = Some(format!("Open profiler: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
                ui.separator();
                self.editor.action_button(ui, FRAME_SELECTION);
                self.editor.navigation_menu(ui);
                let mut grid = self.editor.extensions.current().construction_grid;
                if ui
                    .checkbox(&mut grid, "Construction grid")
                    .on_hover_text("Show world axes and the move snap grid in Edit")
                    .changed()
                    && let Err(error) = self.editor.set_workspace_construction_grid(grid)
                {
                    self.editor.error = Some(format!("Construction grid: {error:#}"));
                }
                let mut motion_vectors = self.editor.motion_vectors;
                if ui
                    .checkbox(&mut motion_vectors, "Motion vectors")
                    .on_hover_text(
                        "Gray is stationary. Red and green show signed motion. Magenta marks rejected history.",
                    )
                    .changed()
                {
                    self.editor.set_motion_vectors(motion_vectors);
                }
                if ui.button("Restore default layout").clicked() {
                    self.close_tool_windows();
                    self.layout.reset();
                    self.viewport_focused = false;
                    ui.close();
                }
                if ui.button("Save layout").clicked() {
                    self.save_layout();
                    ui.close();
                }
            });
            main_menu(ui, "Scene", |ui| {
                if ui
                    .add_enabled(self.editor.scene_navigation_enabled(), egui::Button::new("Open scene…"))
                    .clicked()
                {
                    match self.layout.activate_panel(Panel::Project) {
                        Ok(()) => self.editor.scene_browser.focus_search(),
                        Err(error) => self.editor.error = Some(format!("Open Project: {error:#}")),
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
                if ui.button("Scene Settings").clicked() {
                    if let Err(error) = self.activate_panel(Panel::SceneSettings) {
                        self.editor.error = Some(format!("Open Scene Settings: {error:#}"));
                    }
                    ui.close();
                }
                ui.menu_button("Play controls", |ui| {
                    for action in [PLAY_START, PLAY_PAUSE, PLAY_STEP, PLAY_STOP, APPLY_PLAY_POSITIONS,
                        super::actions::PLAY_MUTE_AUDIO] {
                        self.editor.action_button(ui, action);
                    }
                });
                ui.separator();
                self.scene_run_menu(ui);
            });
            main_menu(ui, "Tools", |ui| {
                self.editor.action_button(ui, FIND);
                for panel in [Panel::ProjectSettings, Panel::Preferences, Panel::ExtensionTools] {
                    if self.ensure_panel_available(panel).is_ok()
                        && ui.button(panel.label()).clicked()
                    {
                        if let Err(error) = self.open_tool(panel) {
                            self.editor.error = Some(format!("Open {}: {error:#}", panel.label()));
                        }
                        self.viewport_focused = false;
                        ui.close();
                    }
                }
                if ui.button("Runtime UI editor").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::RuntimeUi) {
                        self.editor.error = Some(format!("Open runtime UI editor: {error:#}"));
                    } else if self
                        .editor
                        .session
                        .project()
                        .scene_index(Some(&self.editor.selected))
                        .is_ok_and(|index| {
                            self.editor.session.project().scenes[index].has_runtime_ui()
                        })
                        && !self.editor.play.active()
                        && let Err(error) = self.editor.open_ui_authoring()
                    {
                        self.editor.error = Some(format!("Preview: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
                if ui.button("Input Map").clicked() {
                    if let Err(error) = self.open_tool(Panel::ProjectSettings) {
                        self.editor.error = Some(format!("Open Input Map: {error:#}"));
                    } else {
                        self.editor.show_project_input_map();
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
            });
            main_menu(ui, "Help", |ui| {
                ui.label("Click a visible entity to select it.");
                ui.label("Drag a handle to edit. Escape cancels the drag.");
                ui.label("Alt + drag orbits. Middle drag pans. The wheel dollies.");
                ui.label("Hold right mouse to look and fly with WASD, Q and E.");
            });
        });
    }

    fn close_dialog(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::new("unsaved-document")).show(ctx, |ui| {
            ui.heading("Save changes before closing?");
            if let Some(error) = &self.editor.error {
                ui.colored_label(super::ERROR, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Save and close").clicked() {
                    match self.editor.invoke_action(super::actions::SAVE, None) {
                        Ok(()) => self.allow_close = true,
                        Err(error) => self.editor.error = Some(format!("{error:#}")),
                    }
                }
                if ui.button("Discard changes").clicked() {
                    self.allow_close = true;
                }
                ui.button("Keep editing").clicked()
            })
            .inner
        });
        if self.allow_close {
            self.confirm_close = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if response.inner || response.should_close() {
            self.confirm_close = false;
        }
    }
}

struct EditorTabs<'a> {
    editor: &'a mut Editor,
    exporter: &'a mut Exporter,
    export_action: Option<ExportAction>,
    export_starts_allowed: bool,
    viewport_drawn: bool,
    inspector_drawn: bool,
    profiler_drawn: bool,
    scene_opened: bool,
    detach: Option<Panel>,
}

impl TabViewer for EditorTabs<'_> {
    type Tab = Panel;

    fn id(&mut self, panel: &mut Panel) -> egui::Id {
        egui::Id::new(*panel)
    }

    fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
        panel.label().into()
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, panel: &mut Panel, _path: NodePath) {
        if tool_windows::PANELS.contains(panel) && ui.button("Undock").clicked() {
            self.detach = Some(*panel);
            ui.close();
        }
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
            Panel::Hierarchy => {
                let scope =
                    ui.make_persistent_id(self.editor.document.as_ref().map(Document::path));
                ui.push_id(scope, |ui| {
                    ui.add_enabled_ui(!self.editor.play.active(), |ui| self.editor.hierarchy(ui));
                });
            }
            Panel::Project => self.scene_opened = self.editor.project_browser(ui),
            Panel::Assets => self.editor.assets_panel(ui),
            Panel::Prefabs => self.editor.prefab_browser(ui),
            Panel::Input => self.editor.input_panel(ui),
            Panel::RuntimeUi => self.editor.ui_authoring_panel(ui),
            Panel::Export => {
                let root = self.editor.document.as_ref().map(Document::root);
                let available = self.export_starts_allowed
                    && root.is_some()
                    && !self.editor.session.has_active_transaction();
                self.export_action = self.exporter.show(ui, available, root);
            }
            Panel::Inspector => {
                self.inspector_drawn = has_drawable_area(ui);
                if self.inspector_drawn {
                    self.editor.inspector_header(ui);
                    let scroll = egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.add_enabled_ui(!self.editor.play.active(), |ui| {
                            self.editor.inspector(ui)
                        });
                        self.editor.animation_event_log(ui);
                    });
                    settle_inspector_scrollbar(ui.ctx(), &scroll);
                }
            }
            Panel::Console => {
                self.editor.diagnostics(ui);
            }
            Panel::Profiler => {
                self.profiler_drawn = has_drawable_area(ui);
                if self.profiler_drawn {
                    self.editor.profiler_panel(ui);
                }
            }
            Panel::SceneSettings => self.editor.scene_settings_panel(ui),
            Panel::Preferences | Panel::ProjectSettings => {
                tool_windows::settings_panel(self.editor, ui, *panel)
            }
            Panel::ExtensionTools => self.editor.extension_panels(ui),
        }
    }
}

fn main_menu(ui: &mut egui::Ui, title: &'static str, contents: impl FnOnce(&mut egui::Ui)) {
    let group = ui.make_persistent_id("main-menus");
    let id = group.with(title);
    let context = ui.ctx().clone();
    let current = context.data(|data| data.get_temp::<egui::Id>(group));
    let tracked_open = current.filter(|id| egui::Popup::is_id_open(&context, *id));
    let response = ui.add(egui::Button::selectable(tracked_open == Some(id), title).frame(false));
    let popup = egui::Popup::menu(&response).id(id);
    // Hover-switch only within this menubar while egui 0.35 is pinned.
    let popup =
        if response.hovered() && !response.clicked() && tracked_open.is_some_and(|open| open != id)
        {
            popup.open_memory(egui::SetOpenCommand::Bool(true))
        } else {
            popup
        };
    if popup.show(contents).is_some() {
        context.data_mut(|data| data.insert_temp(group, id));
    }
}

fn show_viewport(ui: &mut egui::Ui, editor: &mut Editor) -> bool {
    if !has_drawable_area(ui) {
        return false;
    }
    editor.scene_tab_bar(ui);
    editor.viewport(ui);
    true
}

fn has_drawable_area(ui: &egui::Ui) -> bool {
    let rect = ui.clip_rect().intersect(ui.available_rect_before_wrap());
    ui.is_visible() && rect.width() >= 1.0 && rect.height() >= 1.0
}

fn settle_inspector_scrollbar<R>(
    ctx: &egui::Context,
    scroll: &egui::scroll_area::ScrollAreaOutput<R>,
) {
    let overflow = scroll.content_size.y > scroll.inner_rect.height().ceil();
    // egui 0.35 uses this ID for vertical scrollbar visibility.
    ctx.animate_bool_with_time(scroll.id.with("v"), overflow, 0.0);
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
