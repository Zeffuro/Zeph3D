use std::borrow::Cow;

use eframe::egui::{self, Align, Layout, Pos2, Rect, Stroke, Vec2, vec2};

use super::EditorApp;
use crate::editor::{
    actions::{
        PLAY_PAUSE, PLAY_START, PLAY_STOP, REDO, RUN_CURRENT_SCENE, SAVE, SEARCH_EVERYWHERE, UNDO,
    },
    play::Mode,
};

const ICON_SIZE: Vec2 = vec2(25.0, 23.0);
const MIN_INLINE_HEADER_WIDTH: f32 = 220.0;

impl EditorApp {
    pub(super) fn workbench_toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        let show_viewport_focus = self.editor.play.active() || self.viewport_focused;
        let header = ui
            .horizontal(|ui| {
                self.workbench_edit_tools(ui);
                ui.separator();
                self.editor.toolbar_action(
                    ui,
                    SEARCH_EVERYWHERE,
                    "Search Everywhere",
                    |ui, label| Icon::Search.button(ui, label),
                );
                self.editor_mode_switch(ui);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let tool_count = if show_viewport_focus { 5.0 } else { 4.0 };
                    let run_width =
                        tool_count * ICON_SIZE.x + (tool_count - 1.0) * ui.spacing().item_spacing.x;
                    ui.allocate_ui_with_layout(
                        vec2(run_width, ICON_SIZE.y),
                        Layout::left_to_right(Align::Center),
                        |ui| self.workbench_run_tools(ui, show_viewport_focus),
                    );
                    if ui.available_width() < MIN_INLINE_HEADER_WIDTH {
                        return None;
                    }
                    ui.separator();
                    Some(
                        ui.with_layout(
                            Layout::left_to_right(Align::Center).with_main_wrap(true),
                            |ui| self.editor.project_header(ui, self.viewport_focused),
                        )
                        .inner,
                    )
                })
                .inner
            })
            .inner;
        header.unwrap_or_else(|| {
            ui.horizontal_wrapped(|ui| self.editor.project_header(ui, self.viewport_focused))
                .inner
        })
    }

    fn workbench_edit_tools(&mut self, ui: &mut egui::Ui) {
        for (id, label, icon) in [
            (SAVE, "Save project", Icon::Save),
            (UNDO, "Undo", Icon::Undo),
            (REDO, "Redo", Icon::Redo),
        ] {
            self.editor
                .toolbar_action(ui, id, label, |ui, label| icon.button(ui, label));
        }
    }

    fn workbench_run_tools(&mut self, ui: &mut egui::Ui, show_viewport_focus: bool) {
        if show_viewport_focus {
            let (icon, label) = if self.viewport_focused {
                (Icon::RestoreDocks, "Restore dock layout")
            } else {
                (Icon::FocusViewport, "Focus viewport")
            };
            if icon.button(ui, label).on_hover_text(label).clicked() {
                self.toggle_viewport_focus();
            }
        }
        let (id, label, icon) = match self.editor.play.mode() {
            Mode::Editing => {
                self.editor.scene_browser.sync(&self.editor.session);
                let label = self
                    .editor
                    .scene_browser
                    .index(&self.editor.selected)
                    .map_or(Cow::Borrowed("Play in editor"), |index| {
                        let title = &self.editor.session.project().scenes[index].title;
                        Cow::Owned(format!("Play {title} in editor"))
                    });
                (PLAY_START, label, Icon::Play)
            }
            Mode::Playing => (PLAY_PAUSE, Cow::Borrowed("Pause editor play"), Icon::Pause),
            Mode::Paused => (PLAY_PAUSE, Cow::Borrowed("Resume editor play"), Icon::Play),
        };
        self.editor
            .toolbar_action(ui, id, &label, |ui, label| icon.button(ui, label));
        self.editor
            .toolbar_action(ui, PLAY_STOP, "Stop editor play", |ui, label| {
                Icon::Stop.button(ui, label)
            });
        ui.add_enabled_ui(!self.exporter.player_running(), |ui| {
            self.editor.toolbar_action(
                ui,
                RUN_CURRENT_SCENE,
                "Run current scene externally",
                |ui, label| Icon::ExternalRun.button(ui, label),
            );
        });
        let label = "Standalone run options";
        let response = Icon::RunOptions.button(ui, label);
        egui::Popup::menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.scene_run_menu(ui));
        response.on_hover_text(label);
    }

    pub(super) fn toggle_viewport_focus(&mut self) {
        self.editor.release_game_input();
        self.viewport_focused = !self.viewport_focused;
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Save,
    Undo,
    Redo,
    Play,
    Pause,
    Stop,
    FocusViewport,
    RestoreDocks,
    ExternalRun,
    RunOptions,
    Search,
}

impl Icon {
    fn button(self, ui: &mut egui::Ui, label: &str) -> egui::Response {
        let response = ui.add_sized(ICON_SIZE, egui::Button::new(""));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        let color = ui.style().interact(&response).fg_stroke.color;
        let stroke = Stroke::new(1.25, color);
        let painter = ui.painter();
        let center = response.rect.center();
        let point = |x, y| center + vec2(x, y);
        let path = |points: Vec<Pos2>| painter.add(egui::Shape::line(points, stroke));
        match self {
            Self::Save => {
                path(vec![
                    point(-6.0, -6.0),
                    point(3.0, -6.0),
                    point(6.0, -3.0),
                    point(6.0, 6.0),
                    point(-6.0, 6.0),
                    point(-6.0, -6.0),
                ]);
                path(vec![
                    point(-3.0, 6.0),
                    point(-3.0, 1.0),
                    point(3.0, 1.0),
                    point(3.0, 6.0),
                ]);
                painter.line_segment([point(1.5, -5.0), point(1.5, -2.0)], stroke);
            }
            Self::Undo | Self::Redo => {
                let direction = if matches!(self, Self::Undo) {
                    1.0
                } else {
                    -1.0
                };
                let point = |x: f32, y| point(x * direction, y);
                path(vec![
                    point(-6.5, -1.5),
                    point(0.5, -1.5),
                    point(3.8, 0.0),
                    point(5.5, 2.5),
                    point(5.5, 5.0),
                ]);
                path(vec![point(-2.5, -5.5), point(-6.5, -1.5), point(-2.5, 2.5)]);
            }
            Self::Play => {
                painter.add(egui::Shape::convex_polygon(
                    vec![point(-4.5, -6.0), point(6.0, 0.0), point(-4.5, 6.0)],
                    color,
                    Stroke::NONE,
                ));
            }
            Self::Pause => {
                for x in [-4.5, 1.5] {
                    painter.rect_filled(
                        Rect::from_min_size(point(x, -6.0), vec2(3.0, 12.0)),
                        0.0,
                        color,
                    );
                }
            }
            Self::Stop => {
                painter.rect_filled(Rect::from_center_size(center, vec2(10.0, 10.0)), 0.0, color);
            }
            Self::FocusViewport | Self::RestoreDocks => {
                let focus = matches!(self, Self::FocusViewport);
                let (corner, arm) = if focus { (6.0, 2.0) } else { (2.0, 6.0) };
                for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    path(vec![
                        point(x * arm, y * corner),
                        point(x * corner, y * corner),
                        point(x * corner, y * arm),
                    ]);
                }
            }
            Self::ExternalRun => {
                painter.rect_stroke(
                    Rect::from_min_max(point(-7.0, -3.0), point(4.0, 6.0)),
                    1.0,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                path(vec![point(-1.0, 1.0), point(6.0, -6.0)]);
                path(vec![point(1.5, -6.0), point(6.0, -6.0), point(6.0, -1.5)]);
            }
            Self::RunOptions => {
                path(vec![point(-5.0, -2.0), point(0.0, 3.0), point(5.0, -2.0)]);
            }
            Self::Search => {
                painter.circle_stroke(point(-1.5, -1.5), 4.5, stroke);
                path(vec![point(2.0, 2.0), point(6.0, 6.0)]);
            }
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use zeph_render::editing::EditCommand;

    use super::*;
    use crate::editor::{Document, workspace::SceneRunAction};

    #[test]
    fn workbench_play_names_the_launch_scene_and_follows_runtime_travel() -> anyhow::Result<()> {
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let (document, session) = Document::load(&project)?;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = EditorApp::new(
            &ctx,
            None,
            document,
            session,
            &project,
            crate::editor::workspace::recents::RecentProjects::load(None),
        );
        app.editor.activate_scene_tab("title-screen".into())?;
        assert_ne!(
            app.editor.selected,
            app.editor.session.inspect().default_scene
        );
        let tabs = app.editor.open_scene_tabs().to_vec();
        let draw = |app: &mut EditorApp, width, events| {
            ctx.run_ui(
                egui::RawInput {
                    focused: true,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 420.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.workbench_toolbar(ui);
                },
            )
        };
        let output = draw(&mut app, 1100.0, Vec::new());
        let play = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Path(path) if path.closed && path.points.len() == 3 => {
                    Some(path.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Play icon");
        let pointer = |pressed| egui::Event::PointerButton {
            pos: play,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let start = |app: &mut EditorApp| {
            draw(
                app,
                1100.0,
                vec![egui::Event::PointerMoved(play), pointer(true)],
            );
            let clicked = draw(app, 1100.0, vec![pointer(false)]);
            assert!(clicked.platform_output.events.iter().any(|event| matches!(
                event,
                egui::output::OutputEvent::Clicked(info)
                    if info.label.as_deref() == Some("Play Signal Workshop in editor")
            )));
        };
        let shows = |app: &mut EditorApp, label| {
            draw(app, 1100.0, Vec::new()).shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
        };

        start(&mut app);
        assert!(shows(&mut app, "Editing: Signal Workshop"));
        assert!(shows(&mut app, "Playing: Signal Workshop"));
        app.editor
            .runtime_ui_command(zeph_ui::menu::Command::Activate)?;
        assert!(shows(&mut app, "Editing: Signal Workshop"));
        assert!(shows(&mut app, "Playing: Display and Graphics Exhibit"));
        app.editor.invoke_action(PLAY_PAUSE, None)?;
        assert!(shows(&mut app, "Playing: Display and Graphics Exhibit"));
        assert!(shows(&mut app, "Paused"));
        assert_eq!(app.editor.selected, "title-screen");
        assert_eq!(app.editor.open_scene_tabs(), tabs);

        app.editor.invoke_action(PLAY_STOP, None)?;
        assert!(!shows(&mut app, "Playing: Display and Graphics Exhibit"));
        app.editor.apply_edit(EditCommand::SetSceneTitle {
            scene: "player-settings".into(),
            title: "Signal Workshop".into(),
        })?;
        start(&mut app);
        assert!(shows(&mut app, "Playing: Signal Workshop"));
        app.editor
            .runtime_ui_command(zeph_ui::menu::Command::Activate)?;
        for width in [410.0, 640.0, 1100.0] {
            let output = draw(&mut app, width, Vec::new());
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 420.0));
            let accessibility = output.platform_output.accesskit_update.unwrap();
            for label in [
                "Editing: Signal Workshop (title-screen)",
                "Playing: Signal Workshop (player-settings)",
            ] {
                assert!(output.shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Text(text)
                        if text.galley.text() == label && !text.galley.elided
                        && clipped.clip_rect.intersect(screen).contains_rect(text.visual_bounding_rect()))
                }), "Toolbar label should fit at {width} points: {label}");
                assert!(
                    accessibility.nodes.iter().any(|(_, node)| {
                        node.role() == egui::accesskit::Role::Label && node.value() == Some(label)
                    }),
                    "Toolbar label should be accessible at {width} points: {label}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn workbench_tools_keep_their_edge_anchors_and_separate_run_from_options() -> anyhow::Result<()>
    {
        let project = tempfile::tempdir()?;
        let manifest = project.path().join("project.json");
        fs::write(
            &manifest,
            br#"{"version":1,"title":"Project","default_scene":"level","scenes":[{
              "id":"level","title":"Level","background":[0,0,0],
              "geometry":{"type":"entities","entities":[]}
            }]}"#,
        )?;
        let (document, session) = Document::load(&manifest)?;
        let ctx = egui::Context::default();
        let mut app = EditorApp::new(
            &ctx,
            None,
            document,
            session,
            project.path(),
            crate::editor::workspace::recents::RecentProjects::load(None),
        );
        let draw = |app: &mut EditorApp, width, events| {
            ctx.run_ui(
                egui::RawInput {
                    focused: true,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 420.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.workbench_toolbar(ui);
                },
            )
        };
        let positions = |output: &egui::FullOutput| {
            let shapes = &output.shapes;
            let save = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Path(path)
                        if path.points.len() == 6 && path.points.first() == path.points.last() =>
                    {
                        Some(path.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("Save icon");
            let stop = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(shape) if shape.rect.size() == vec2(10.0, 10.0) => {
                        Some(shape.rect.center())
                    }
                    _ => None,
                })
                .expect("Stop icon");
            let external_run = shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(shape) if shape.rect.size() == vec2(11.0, 9.0) => {
                        Some(shape.rect.center())
                    }
                    _ => None,
                })
                .expect("External Run icon");
            (save, stop, external_run)
        };
        let (save, stop, run) = positions(&draw(&mut app, 880.0, Vec::new()));
        assert!(save.x < 40.0);
        assert!(run.x > 820.0);
        assert_eq!(save.y, stop.y);
        assert!(stop.x < run.x);

        let title = "Long Project Name for the External Run Toolbar".repeat(4);
        app.editor.session.execute(EditCommand::SetProjectTitle {
            title: title.clone(),
        })?;
        app.open_runtime_ui_tool(None)?;
        assert!(app.editor.ui_design_active());
        app.viewport_focused = true;
        app.editor.error = Some("Example error".into());
        let wide = draw(&mut app, 880.0, Vec::new());
        assert_eq!(positions(&wide), (save, stop, run));
        let narrow = draw(&mut app, 410.0, Vec::new());
        let (narrow_save, narrow_stop, narrow_run) = positions(&narrow);
        assert_eq!(narrow_save, save);
        assert_eq!(narrow_stop + vec2(470.0, 0.0), stop);
        assert_eq!(narrow_run + vec2(470.0, 0.0), run);
        for output in [&wide, &narrow] {
            let bounds = |label| {
                output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing toolbar label: {label}"))
            };
            let title_bounds = bounds(title.as_str());
            for label in [
                "Scene",
                "UI Design",
                "Zeph3D",
                "Unsaved",
                "Focused viewport",
                "Error",
            ] {
                assert!(
                    !title_bounds.intersects(bounds(label)),
                    "Title overlaps {label}"
                );
            }
        }

        let click = |app: &mut EditorApp, pos| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(
                app,
                410.0,
                vec![egui::Event::PointerMoved(pos), button(true)],
            );
            draw(app, 410.0, vec![button(false)]);
            draw(app, 410.0, Vec::new())
        };
        let options = narrow
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Path(path)
                    if path.points.len() == 3
                        && path.points[1] - path.points[0] == vec2(5.0, 5.0)
                        && path.points[2] - path.points[1] == vec2(5.0, -5.0) =>
                {
                    Some(path.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Standalone run options icon");
        let menu = click(&mut app, options);
        assert!(app.editor.scene_run_action.is_none());
        assert!(menu.shapes.iter().any(|clipped| matches!(&clipped.shape,
            egui::Shape::Text(text) if text.galley.text() == "Use project graphics"
        )));
        let settings = menu
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "Open Project Settings" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Project Settings entry");
        click(&mut app, settings);
        assert!(
            app.tool_windows
                .contains(super::super::Panel::ProjectSettings)
        );
        click(&mut app, narrow_run);
        assert!(matches!(
            app.editor.scene_run_action,
            Some(SceneRunAction::Current)
        ));
        assert!(matches!(app.editor.play.mode(), Mode::Editing));
        Ok(())
    }
}
