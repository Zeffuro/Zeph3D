use std::{borrow::Cow, fmt::Write, ops::Range, time::Instant};

use eframe::egui;

use crate::editor::preferences::ConsoleTimestamps;

use super::{Log, LogLevel, LogTarget, Profiler};

mod command;
mod time;
pub(super) use time::wall_time;

#[cfg(test)]
pub(in crate::editor) fn link_rect(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
    use egui::epaint::text::ByteRangeExt;

    output.shapes.iter().find_map(|clipped| {
        let egui::Shape::Text(text) = &clipped.shape else {
            return None;
        };
        let galley = &text.galley;
        let rect = if galley.text() == label {
            galley.rect
        } else {
            let range = galley.job.sections.iter().find_map(|section| {
                (!section.format.underline.is_empty()
                    && section.byte_range.slice(galley.text()) == label)
                    .then(|| section.byte_range.as_usize())
            })?;
            inline_rect(galley, &range)?
        };
        Some(rect.translate(text.pos.to_vec2()))
    })
}

pub(super) struct Console {
    start: Instant,
    query: String,
    level: Option<LogLevel>,
    visible: Vec<usize>,
    command: command::Prompt,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            query: String::new(),
            level: None,
            visible: Vec::new(),
            command: command::Prompt::default(),
        }
    }
}

impl Profiler {
    pub(in crate::editor) fn show_console(
        &mut self,
        ui: &mut egui::Ui,
        adapter: Option<&str>,
        timestamps: ConsoleTimestamps,
    ) -> Option<LogTarget> {
        let copy = self.console_filters(ui, adapter);
        ui.separator();
        self.console_messages(ui, timestamps, copy)
    }

    fn console_filters(&mut self, ui: &mut egui::Ui, adapter: Option<&str>) -> bool {
        let console = &mut self.console;
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut console.query)
                    .hint_text("Search messages")
                    .desired_width(152.0)
                    .char_limit(128),
            );
            ui.ctx()
                .accesskit_node_builder(search.id, |node| node.set_label("Search messages"));
            for (level, title) in [
                (None, "All"),
                (Some(LogLevel::Status), "Messages"),
                (Some(LogLevel::Error), "Errors"),
            ] {
                ui.selectable_value(&mut console.level, level, title);
            }
            copy = ui
                .add_enabled(!self.logs.is_empty(), egui::Button::new("Copy"))
                .on_hover_text("Copy messages shown by the current filters")
                .clicked();
            if ui
                .add_enabled(!self.logs.is_empty(), egui::Button::new("Clear"))
                .clicked()
            {
                self.logs.clear();
            }
            if let Some(adapter) = adapter {
                ui.weak(adapter);
            }
        });
        copy
    }

    fn console_messages(
        &mut self,
        ui: &mut egui::Ui,
        timestamps: ConsoleTimestamps,
        copy: bool,
    ) -> Option<LogTarget> {
        let console = &mut self.console;
        let query = console.query.trim().to_lowercase();
        console.visible.clear();
        console
            .visible
            .extend(self.logs.iter().enumerate().filter_map(|(index, log)| {
                (console.level.is_none_or(|level| level == log.level)
                    && (query.is_empty()
                        || log.message.to_lowercase().contains(&query)
                        || log.links.iter().any(|link| link.target.matches(&query))))
                .then_some(index)
            }));
        if copy && !console.visible.is_empty() {
            let mut messages = String::new();
            for &index in &console.visible {
                let log = &self.logs[index];
                let _ = writeln!(messages, "{}", entry(console.start, log, timestamps));
            }
            ui.ctx().copy_text(messages);
        }
        if console.visible.is_empty() {
            ui.weak(if self.logs.is_empty() {
                "No messages"
            } else {
                "No matching messages"
            });
            return None;
        }
        let height = ui
            .spacing()
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Monospace));
        ui.spacing_mut().scroll.floating = false;
        let mut target = None;
        egui::ScrollArea::vertical()
            .id_salt("console-messages")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .stick_to_bottom(true)
            .show_rows(ui, height, console.visible.len(), |ui, rows| {
                for row in rows {
                    let log = &self.logs[console.visible[row]];
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.weak(
                                egui::RichText::new(timestamp(console.start, log, timestamps))
                                    .monospace(),
                            )
                            .on_hover_text(match timestamps {
                                ConsoleTimestamps::WallClock => "Local time unless marked UTC",
                                ConsoleTimestamps::Elapsed => "Time since the Console started",
                            });
                            let tint = if log.level == LogLevel::Error {
                                ui.visuals().error_fg_color
                            } else {
                                crate::editor::theme::accent(ui)
                            };
                            ui.colored_label(tint, level_name(log.level));
                            if log.occurrences > 1 {
                                ui.label(
                                    egui::RichText::new(format!("×{}", log.occurrences))
                                        .color(tint)
                                        .strong(),
                                )
                                .on_hover_text(format!("{} occurrences", log.occurrences));
                            }
                            let message_ui = MessageUi {
                                start: console.start,
                                log,
                                timestamps,
                            };
                            for link in log.links.iter().filter(|link| link.inline.is_none()) {
                                message_ui.link(ui, &link.target, &mut target);
                            }
                            message_ui.text(ui, &mut target);
                        },
                    );
                }
            });
        target
    }
}

struct MessageUi<'a> {
    start: Instant,
    log: &'a Log,
    timestamps: ConsoleTimestamps,
}

impl MessageUi<'_> {
    fn text(&self, ui: &mut egui::Ui, selected: &mut Option<LogTarget>) {
        let text = &self.log.message;
        let normal = egui::TextFormat {
            font_id: egui::TextStyle::Monospace.resolve(ui.style()),
            color: egui::Color32::PLACEHOLDER,
            ..Default::default()
        };
        let color = ui.visuals().hyperlink_color;
        let hyperlink = egui::TextFormat {
            color,
            underline: egui::Stroke::new(1.0, color),
            ..normal.clone()
        };
        let mut job = egui::text::LayoutJob::default();
        let inline = self
            .log
            .links
            .iter()
            .filter_map(|link| link.inline.as_ref().map(|range| (range, &link.target)));
        let mut end = 0;
        // Selection copies one galley verbatim. Across widgets, egui inserts spaces.
        for (range, _) in inline.clone() {
            job.append(&text[end..range.start], 0.0, normal.clone());
            job.append(&text[range.clone()], 0.0, hyperlink.clone());
            end = range.end;
        }
        job.append(&text[end..], 0.0, normal);
        let (pos, galley, response) = egui::Label::new(job)
            .sense(egui::Sense::click())
            .truncate()
            .layout_in_ui(ui);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), text)
        });
        if ui.is_rect_visible(response.rect) {
            for (range, link) in inline {
                if let Some(rect) = inline_rect(&galley, range) {
                    let hit = ui.interact(
                        rect.translate(pos.to_vec2()),
                        response.id.with(range.start),
                        egui::Sense::click(),
                    );
                    hit.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Link,
                            ui.is_enabled(),
                            link.label(),
                        )
                    });
                    self.link_response(hit, link, selected);
                }
            }
            let color = ui.style().interact(&response).text_color();
            if ui.style().interaction.selectable_labels {
                egui::text_selection::LabelSelectionState::label_text_selection(
                    ui,
                    &response,
                    pos,
                    galley,
                    color,
                    egui::Stroke::NONE,
                );
            } else {
                ui.painter().galley(pos, galley, color);
            }
        }
        let response = response.on_hover_ui(|ui| {
            ui.label(text);
            if self.log.truncated {
                ui.weak("Message truncated");
            }
        });
        self.context_menu(response, selected);
    }

    fn link(&self, ui: &mut egui::Ui, link: &LogTarget, selected: &mut Option<LogTarget>) {
        let response = ui.link(egui::RichText::new(link.label()).monospace());
        self.link_response(response, link, selected);
    }

    fn link_response(
        &self,
        response: egui::Response,
        link: &LogTarget,
        selected: &mut Option<LogTarget>,
    ) {
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(link.action());
        if response.clicked() {
            *selected = Some(link.clone());
        }
        self.context_menu(response, selected);
    }

    fn context_menu(&self, response: egui::Response, selected: &mut Option<LogTarget>) {
        response.context_menu(|ui| {
            for link in &self.log.links {
                if ui.button(link.target.action()).clicked() {
                    *selected = Some(link.target.clone());
                    ui.close();
                }
            }
            if ui.button("Copy entry").clicked() {
                ui.ctx()
                    .copy_text(entry(self.start, self.log, self.timestamps));
                ui.close();
            }
        });
    }
}

fn inline_rect(galley: &egui::Galley, byte_range: &Range<usize>) -> Option<egui::Rect> {
    let text = galley.text();
    let start = text[..byte_range.start].chars().count();
    let end = start + text[byte_range.clone()].chars().count();
    let row = galley.rows.first()?;
    let visible_end = row.glyphs.len().saturating_sub(usize::from(galley.elided));
    if start >= visible_end {
        return None;
    }
    let cursor = |index| galley.pos_from_cursor(egui::text::CCursor::new(index));
    Some(cursor(start).union(cursor(end.min(visible_end))))
}

fn level_name(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Status => "Info",
        LogLevel::Error => "Error",
    }
}

fn entry(start: Instant, log: &Log, timestamps: ConsoleTimestamps) -> String {
    let mut entry = format!(
        "{}  {}",
        timestamp(start, log, timestamps),
        level_name(log.level)
    );
    if log.occurrences > 1 {
        let _ = write!(entry, " ×{}", log.occurrences);
    }
    let _ = write!(entry, "  {}", log.message);
    for link in log.links.iter().filter(|link| link.inline.is_none()) {
        let _ = write!(entry, " [{}]", link.target.context());
    }
    entry
}

fn timestamp(start: Instant, log: &Log, timestamps: ConsoleTimestamps) -> Cow<'_, str> {
    match timestamps {
        ConsoleTimestamps::WallClock => Cow::Borrowed(&log.wall_time),
        ConsoleTimestamps::Elapsed => {
            let ms = log.recorded.saturating_duration_since(start).as_millis();
            Cow::Owned(format!(
                "{:02}:{:02}.{:03}",
                ms / 60_000,
                ms / 1000 % 60,
                ms % 1000
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::profiler::LogLocation;
    use std::time::Duration;

    #[cfg(feature = "luau")]
    #[test]
    fn rejected_luau_attachment_links_actor_and_script_and_copies_exact_text() -> anyhow::Result<()>
    {
        use crate::editor::{Document, Editor, workspace::EditorApp};
        use zeph_render::{
            components::{ComponentValue, LUAU_SCRIPT_ID},
            editing::{EditCommand, EntityPropertyEdit},
        };

        let project = tempfile::tempdir()?;
        let root = project.path();
        std::fs::write(
            root.join("project.json"),
            br#"{
            "version":1,"title":"Script Conflict","default_scene":"lab",
            "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
                "type":"entities","entities":[{"id":"entity-4","name":"Actor",
                "components":[{"type":"zeph/luau-script","version":1,"fields":{}}]}],
                "character":{"actor":"entity-4","colliders":[]}
            }}]
        }"#,
        )?;
        std::fs::create_dir_all(root.join("assets/script"))?;
        std::fs::write(
            root.join("assets/script/motion.luau"),
            "return function() return {} end\n",
        )?;
        let context = egui::Context::default();
        let (document, session) = Document::load(root)?;
        let mut editor = Editor::new(&context, None, document, session, root);
        let before = editor.session.manifest_json()?;
        let asset = zeph_asset::AssetId::parse("script/motion")?;
        editor.execute(EditCommand::SetEntityProperty {
            scene: "lab".into(),
            entities: vec!["entity-4".into()],
            property: EntityPropertyEdit::Component {
                component: LUAU_SCRIPT_ID.into(),
                property: "source".into(),
                value: Some(ComponentValue::Reference(asset.as_str().into())),
            },
        });
        assert_eq!(editor.session.manifest_json()?, before);
        assert!(!editor.session.can_undo());
        editor.note_console_status();
        let message = editor.error.as_deref().expect("rejected attachment");
        assert!(message.ends_with(
            r#"Luau Script on "entity-4" (script/motion) needs an entity without a gameplay or physics controller"#
        ));
        let message = message.to_owned();

        let mut app = EditorApp::from_editor(editor, root, None);
        app.editor.entities.clear_selection();
        let frame = |app: &mut EditorApp, events| {
            let mut selected = None;
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100.0, 360.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    selected = app
                        .editor
                        .profiler
                        .show_console(ui, None, Default::default());
                },
            );
            (output, selected)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, vec![]);
        let (output, _) = frame(&mut app, vec![]);
        let rect = link_rect(&output, &message).expect("complete diagnostic");
        let start = egui::pos2(rect.left() + 0.5, rect.center().y);
        let end = egui::pos2(rect.right() - 0.5, rect.center().y);
        frame(
            &mut app,
            vec![egui::Event::PointerMoved(start), button(start, true)],
        );
        frame(&mut app, vec![egui::Event::PointerMoved(end)]);
        frame(&mut app, vec![button(end, false)]);
        let (copied, _) = frame(&mut app, vec![egui::Event::Copy]);
        assert!(
            copied
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(message))
        );

        for (label, expected) in [
            (
                "entity-4",
                LogTarget::Entity(LogLocation {
                    scene: "lab".into(),
                    entity: "entity-4".into(),
                }),
            ),
            ("script/motion", LogTarget::Script(asset)),
        ] {
            let (output, _) = frame(&mut app, vec![]);
            let pos = link_rect(&output, label).expect("diagnostic link").center();
            frame(
                &mut app,
                vec![egui::Event::PointerMoved(pos), button(pos, true)],
            );
            let selected = frame(&mut app, vec![button(pos, false)])
                .1
                .expect("clicked link");
            assert_eq!(selected, expected);
            app.open_console_target(selected)?;
        }
        assert_eq!(app.editor.entities.selected(), Some("entity-4"));
        assert!(app.editor.script_editor.take_focus_request());
        Ok(())
    }

    #[test]
    fn console_entity_links_keep_the_logged_scene() {
        let context = egui::Context::default();
        let mut profiler = Profiler::default();
        let problem = "Luau Script on \"entity-4\" needs a free translation driver";
        profiler.note_scene_status("Play", Some(problem), Some("first"));
        profiler.note_scene_status("Play", Some(problem), Some("second"));
        assert_eq!(profiler.logs.len(), 3);
        let mut frame = |events| {
            let mut selected = None;
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(740.0, 360.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    selected = profiler.show_console(ui, None, ConsoleTimestamps::default());
                },
            );
            (output, selected)
        };
        frame(vec![]);
        let (output, _) = frame(vec![]);
        let pos = link_rect(&output, "entity-4")
            .expect("entity link")
            .center();
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), click(true)]);
        let (_, selected) = frame(vec![click(false)]);
        let Some(LogTarget::Entity(target)) = selected else {
            panic!("expected entity click")
        };
        assert_eq!(target.entity, "entity-4");
        assert_eq!(target.scene, "first");
    }

    #[test]
    fn console_explicit_entity_and_script_links_share_a_row() {
        let context = egui::Context::default();
        let mut profiler = Profiler::default();
        let location = LogLocation {
            scene: "first".into(),
            entity: "entity-4".into(),
        };
        let script = zeph_asset::AssetId::parse("plugin/stuff").unwrap();
        let related = zeph_asset::AssetId::parse("script/motion").unwrap();
        let problem = r#"Rust Script plugin/stuff: entity "entity-4" cannot use Rust Script and Luau Script together"#;
        profiler.note_linked_error(
            problem,
            [
                LogTarget::Entity(location.clone()),
                LogTarget::Script(script.clone()),
                LogTarget::Script(related.clone()),
            ],
        );
        let copied = entry(
            profiler.console.start,
            &profiler.logs[0],
            ConsoleTimestamps::default(),
        );
        assert!(copied.ends_with(&format!("{problem} [Script script/motion]")));
        let mut frame = |events| {
            let mut selected = None;
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(740.0, 330.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    selected = profiler.show_console(ui, None, ConsoleTimestamps::default());
                },
            );
            (output, selected)
        };
        frame(vec![]);
        for (label, expected) in [
            ("entity-4", LogTarget::Entity(location)),
            ("plugin/stuff", LogTarget::Script(script)),
            ("script/motion", LogTarget::Script(related)),
        ] {
            let (output, _) = frame(vec![]);
            let pos = link_rect(&output, label).expect("typed link").center();
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(pos), click(true)]);
            assert_eq!(frame(vec![click(false)]).1, Some(expected));
        }
    }

    #[test]
    fn console_time_format_can_change_for_existing_entries() {
        let mut profiler = Profiler::default();
        profiler.note_command_error("Missing scene", None);
        let start = profiler.console.start;
        let log = profiler.logs.front_mut().unwrap();
        log.wall_time = "17:32:18.409".into();
        log.recorded = start + Duration::from_millis(94_592);

        assert_eq!(
            timestamp(start, log, ConsoleTimestamps::default()),
            "17:32:18.409"
        );
        assert_eq!(
            entry(start, log, ConsoleTimestamps::default()),
            "17:32:18.409  Error  Missing scene"
        );
        assert_eq!(
            timestamp(start, log, ConsoleTimestamps::Elapsed),
            "01:34.592"
        );
        assert_eq!(
            entry(start, log, ConsoleTimestamps::Elapsed),
            "01:34.592  Error  Missing scene"
        );
    }

    #[test]
    fn rejected_editor_actions_show_one_counted_console_row() -> anyhow::Result<()> {
        use crate::editor::Editor;
        use std::path::Path;
        use zeph_render::editing::{EditCommand, EditSession};

        let session = EditSession::read_manifest(
            &br#"{
            "version":1,"title":"Console","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
        }"#[..],
        )?;
        let mut editor = Editor::from_session(session, Path::new("."), None);
        for _ in 0..2 {
            editor.execute(EditCommand::RenameEntity {
                scene: "main".into(),
                entity: "missing".into(),
                name: "Renamed".into(),
            });
            for _ in 0..3 {
                editor.note_console_status();
            }
        }
        let mut errors = editor
            .profiler
            .logs
            .iter()
            .filter(|log| log.level == LogLevel::Error);
        let error = errors.next().expect("rejected edit in Console");
        assert!(errors.next().is_none());
        assert_eq!(error.occurrences, 2);
        assert!(
            entry(editor.profiler.console.start, error, Default::default())
                .ends_with("  Error ×2  unknown entity \"missing\"")
        );
        assert!(!editor.session.can_undo());

        let ctx = egui::Context::default();
        editor.profiler.console.level = Some(LogLevel::Error);
        editor.profiler.console.query = "missing".into();
        let mut frame = || {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(870.0, 250.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    editor.profiler.show_console(ui, None, Default::default());
                },
            )
        };
        frame();
        assert!(link_rect(&frame(), "×2").is_some());
        Ok(())
    }

    #[test]
    fn virtual_console_rows_keep_their_pitch_when_the_pointer_moves() {
        let context = egui::Context::default();
        let mut profiler = Profiler::default();
        for index in 0..15 {
            profiler.note_status(&format!("Console message {index}"), None);
        }
        let mut frame = |pointer| {
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 164.0),
                    )),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.spacing_mut().interact_size.y = 21.0;
                        ui.spacing_mut().item_spacing.y = 3.0;
                        profiler.show_console(ui, None, ConsoleTimestamps::default());
                    });
                },
            );
            let mut rows = Vec::new();
            for item in &output.shapes {
                heights(&item.shape, &mut rows);
            }
            rows
        };
        let outside = egui::pos2(545.0, 80.0);
        frame(outside);
        frame(outside);
        let baseline = frame(outside);
        assert!(baseline.len() >= 3, "{baseline:?}");
        assert!(
            baseline
                .windows(2)
                .all(|pair| (pair[1] - pair[0] - 24.0).abs() < 0.1),
            "{baseline:?}"
        );
        assert_eq!(frame(egui::pos2(506.0, 94.0)), baseline);
        assert_eq!(frame(egui::pos2(430.0, 147.0)), baseline);
        assert_eq!(frame(outside), baseline);
    }

    fn heights(shape: &egui::Shape, rows: &mut Vec<f32>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Console message ") => {
                rows.push(text.pos.y)
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| heights(shape, rows)),
            _ => {}
        }
    }
}
