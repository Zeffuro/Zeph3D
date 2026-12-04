use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use eframe::egui;

use super::{EditorApp, Panel};
use crate::editor::{
    profiler::LogLocation, script_editor::ScriptFile, ui_authoring::WidgetSelection,
};

mod catalog;
mod gesture;
#[cfg(test)]
mod tests;
mod text;

use catalog::{Catalog, Category, ResultRow, Target};
use text::{Corpus, SearchJob, TextResults, TextScope, TextTarget};

const TEXT_DELAY: Duration = Duration::from_millis(180);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor) enum Mode {
    Named,
    Text,
}

#[derive(Default)]
pub(super) struct Search {
    popup: Option<Popup>,
    taps: gesture::DoubleShift,
}

struct Popup {
    mode: Mode,
    catalog: Option<Catalog>,
    named_results: Option<Vec<ResultRow>>,
    query: String,
    category: Option<Category>,
    scope: TextScope,
    changed_at: Option<Instant>,
    job: Option<SearchJob>,
    results: Option<TextResults>,
    error: Option<String>,
    cursor: usize,
    grab_focus: bool,
}

enum Open {
    Named(Target),
    Text(TextTarget, bool),
}

impl EditorApp {
    pub(super) fn project_search_open(&self) -> bool {
        self.search.popup.is_some()
    }

    pub(super) fn route_project_search_shortcut(&mut self, ctx: &egui::Context) {
        if !self.project_search_open()
            && !self.confirm_close
            && self.document_dialog.is_none()
            && !self.help.is_open()
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
        {
            self.editor.handle_search_shortcut(ctx);
            self.open_requested_search(ctx);
        }
    }

    pub(super) fn project_search_blocked(&mut self) {
        self.search.taps.reset();
    }

    pub(super) fn should_open_search(&mut self, ctx: &egui::Context) -> bool {
        let enabled = self.editor.extensions.current().search_double_shift
            && self.editor.scene_navigation_enabled()
            && !self.editor.navigation.capturing()
            && !self.editor.terrain_tools.capturing()
            && !ctx.any_popup_open()
            && !ctx.text_edit_focused()
            && ctx.memory(|memory| memory.top_modal_layer().is_none())
            && !self.editor.palette.is_open()
            && self.search.popup.is_none();
        self.search.taps.observe(ctx, enabled)
    }

    pub(super) fn open_requested_search(&mut self, ctx: &egui::Context) {
        let Some(mode) = self.editor.search_request.take() else {
            return;
        };
        if !self.editor.scene_navigation_enabled() || self.editor.navigation.capturing() {
            return;
        }
        let catalog = (mode == Mode::Named).then(|| {
            self.editor.refresh_project_search_scripts();
            Catalog::snapshot(&self.editor)
        });
        self.search.taps.reset();
        self.search.popup = Some(Popup {
            mode,
            catalog,
            named_results: None,
            query: String::new(),
            category: None,
            scope: TextScope::All,
            changed_at: None,
            job: None,
            results: None,
            error: None,
            cursor: 0,
            grab_focus: true,
        });
        ctx.memory_mut(|memory| memory.request_focus(search_input()));
        ctx.request_repaint();
    }

    pub(super) fn show_project_search(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut search) = self.search.popup.take() else {
            return false;
        };
        if !self.editor.scene_navigation_enabled() {
            self.project_search_blocked();
            return false;
        }
        search.update_text(self, ctx);
        let response = egui::Modal::new(egui::Id::new("project-search")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 40.0).clamp(240.0, 620.0));
            ui.heading(match search.mode {
                Mode::Named => "Search Everywhere",
                Mode::Text => "Find in Files",
            });
            let keys = RowKeys::read(ui);
            let input = ui.add(
                egui::TextEdit::singleline(&mut search.query)
                    .id(search_input())
                    .hint_text(match search.mode {
                        Mode::Named => "Search this project",
                        Mode::Text => "Search script source and UI text",
                    })
                    .char_limit(256)
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut search.grab_focus) {
                input.request_focus();
            }
            let changed_scope = search.filters(ui);
            if input.changed() || changed_scope {
                search.restart();
                if changed_scope {
                    input.request_focus();
                }
                ctx.request_repaint();
            }
            ui.separator();
            let height = (ctx.content_rect().height() - 230.0).clamp(110.0, 360.0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height + 42.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| search.rows(ui, keys, height),
            )
            .inner
        });
        let close = response.inner.is_some() || response.should_close();
        if close {
            ctx.memory_mut(|memory| memory.surrender_focus(search_input()));
        }
        if let Some(target) = response.inner {
            if let Err(error) = self.open_search_result(ctx, target) {
                self.editor.error = Some(format!("Open search result: {error:#}"));
            }
            ctx.request_repaint();
        } else if !close {
            self.search.popup = Some(search);
        }
        true
    }

    fn open_search_result(&mut self, ctx: &egui::Context, target: Open) -> Result<()> {
        ensure!(
            self.editor.finish_ui_widget_input(ctx),
            "Finish the current widget edit"
        );
        let edit_text = matches!(&target, Open::Text(_, true));
        match target {
            Open::Named(Target::Scene(scene)) => {
                if self.editor.selected != scene {
                    self.editor.activate_scene_tab(scene)?;
                }
                self.activate_panel(Panel::Viewport)
            }
            Open::Named(Target::Entity { scene, entity }) => {
                self.editor
                    .select_console_entity(LogLocation { scene, entity })?;
                self.editor.entities.reveal_selected();
                self.activate_panel(Panel::Hierarchy)?;
                self.activate_panel(Panel::Inspector)
            }
            Open::Named(Target::Widget {
                scene,
                document,
                widget,
                ..
            })
            | Open::Text(
                TextTarget::Widget {
                    scene,
                    document,
                    widget,
                    ..
                },
                _,
            ) => {
                if self.editor.selected != scene {
                    self.editor.activate_scene_tab(scene)?;
                }
                self.open_runtime_ui_tool(Some(WidgetSelection { document, widget }))?;
                if edit_text {
                    self.editor.focus_runtime_ui_text();
                }
                Ok(())
            }
            Open::Named(Target::Asset(path)) => {
                self.editor.assets.reveal_search_asset(path)?;
                self.activate_panel(Panel::Assets)
            }
            Open::Named(Target::Script(file)) => self.open_search_script(file, None),
            Open::Text(TextTarget::Script { file, line }, _) => {
                self.open_search_script(file, Some(line))
            }
            Open::Named(Target::Action(id)) if id.contains('/') => {
                self.editor.invoke_action(&id, None)
            }
            Open::Named(Target::Action(id)) => self.editor.start_action(&id, ctx),
        }
    }

    fn open_search_script(&mut self, file: ScriptFile, line: Option<usize>) -> Result<()> {
        self.editor
            .script_editor
            .open_search_hit(&self.editor.assets, file, line)?;
        self.activate_panel(Panel::ScriptEditor)
    }
}

fn search_input() -> egui::Id {
    egui::Id::new("editor-project-search-query")
}

impl Popup {
    fn restart(&mut self) {
        self.cursor = 0;
        self.job = None;
        self.results = None;
        self.named_results = None;
        self.error = None;
        self.changed_at = (self.mode == Mode::Text && !self.query.is_empty()).then(Instant::now);
    }

    fn update_text(&mut self, app: &mut EditorApp, ctx: &egui::Context) {
        if let Some(job) = &self.job {
            match job.poll() {
                Ok(None) => {}
                Ok(Some(results)) => {
                    self.job = None;
                    self.results = Some(results);
                }
                Err(error) => {
                    self.job = None;
                    self.error = Some(format!("Search stopped: {error}"));
                }
            }
        }
        let Some(changed_at) = self.changed_at else {
            return;
        };
        let delay = TEXT_DELAY.saturating_sub(changed_at.elapsed());
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        self.changed_at = None;
        let corpus = Corpus::capture(&app.editor, self.scope);
        match SearchJob::start(corpus, self.query.clone(), ctx.clone()) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.error = Some(format!("Start search: {error}")),
        }
    }

    fn filters(&mut self, ui: &mut egui::Ui) -> bool {
        if self.mode == Mode::Named {
            let before = self.category;
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.category, None, "All");
                for category in Category::ALL {
                    ui.selectable_value(&mut self.category, Some(category), category.label());
                }
            });
            before != self.category
        } else {
            let before = self.scope;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.scope, TextScope::All, "All");
                ui.selectable_value(&mut self.scope, TextScope::Scripts, "Scripts");
                ui.selectable_value(&mut self.scope, TextScope::Widgets, "UI Text");
            });
            before != self.scope
        }
    }

    fn rows(&mut self, ui: &mut egui::Ui, keys: RowKeys, height: f32) -> Option<Open> {
        if let Some(catalog) = &self.catalog {
            let results = self.named_results.get_or_insert_with(|| {
                catalog
                    .matches(&self.query, self.category)
                    .into_iter()
                    .cloned()
                    .collect()
            });
            if results.is_empty() {
                ui.weak("No matching results");
                return None;
            }
            let mut list = ResultList::new(self.cursor, results.len(), keys);
            egui::ScrollArea::vertical()
                .id_salt("search-named")
                .max_height(height)
                .show(ui, |ui| {
                    for (index, row) in results.iter().enumerate() {
                        let context = format!("{} / {}", row.category.label(), row.context);
                        list.row(
                            ui,
                            index,
                            &row.title,
                            &context,
                            row.unavailable.as_deref(),
                            true,
                            || Open::Named(row.target.clone()),
                        );
                    }
                });
            self.cursor = list.cursor;
            return list.open;
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if self.job.is_some() || self.changed_at.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Searching…");
            });
        } else if let Some(results) = &self.results {
            if results.hits.is_empty() {
                ui.weak("No matching text");
            } else {
                let mut list = ResultList::new(self.cursor, results.hits.len(), keys);
                egui::ScrollArea::vertical()
                    .id_salt("search-text")
                    .max_height(height)
                    .show(ui, |ui| {
                        for (index, hit) in results.hits.iter().enumerate() {
                            list.row(ui, index, &hit.preview, &hit.location, None, false, || {
                                Open::Text(hit.target.clone(), false)
                            });
                        }
                    });
                self.cursor = list.cursor;
                let target = &results.hits[self.cursor].target;
                if list.open.is_some() {
                    return list.open;
                }
                let mut action = None;
                ui.horizontal(|ui| {
                    if ui.button("Open Result").clicked() {
                        action = Some(Open::Text(target.clone(), false));
                    }
                    if matches!(target, TextTarget::Widget { .. })
                        && ui.button("Edit Text").clicked()
                    {
                        action = Some(Open::Text(target.clone(), true));
                    }
                });
                if action.is_some() {
                    return action;
                }
                if results.truncated {
                    ui.weak("More matches. Narrow the search to see them.");
                }
            }
            if results.skipped > 0 {
                ui.weak(format!("{} script files skipped", results.skipped));
            }
        }
        None
    }
}

struct RowKeys {
    offset: isize,
    open: bool,
}

impl RowKeys {
    fn read(ui: &egui::Ui) -> Self {
        ui.input_mut(|input| {
            use egui::{Key, Modifiers};
            Self {
                offset: isize::from(input.consume_key(Modifiers::NONE, Key::ArrowDown))
                    - isize::from(input.consume_key(Modifiers::NONE, Key::ArrowUp)),
                open: input.consume_key(Modifiers::NONE, Key::Enter),
            }
        })
    }
}

struct ResultList {
    cursor: usize,
    keys: RowKeys,
    open: Option<Open>,
}

impl ResultList {
    fn new(cursor: usize, len: usize, keys: RowKeys) -> Self {
        Self {
            cursor: cursor
                .saturating_add_signed(keys.offset)
                .min(len.saturating_sub(1)),
            keys,
            open: None,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Heterogeneous search hits share the renderer and supply lazy open actions"
    )]
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        title: &str,
        context: &str,
        unavailable: Option<&str>,
        single_click_opens: bool,
        target: impl FnOnce() -> Open,
    ) {
        let selected = self.cursor == index;
        let button = egui::Button::new(title.lines().next().unwrap_or(""))
            .shortcut_text(context)
            .selected(selected)
            .truncate()
            .min_size(egui::vec2(ui.available_width(), 22.0));
        let response = ui.add_enabled(unavailable.is_none(), button);
        if selected && self.keys.offset != 0 {
            response.scroll_to_me(None);
        }
        if response.clicked() {
            self.cursor = index;
        }
        if response.double_clicked()
            || (single_click_opens && response.clicked())
            || (selected && self.keys.open && unavailable.is_none())
        {
            self.open = Some(target());
        }
        if let Some(reason) = unavailable {
            response.on_disabled_hover_text(reason);
        } else {
            response.on_hover_text(format!("{title}\n{context}"));
        }
    }
}
