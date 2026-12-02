use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
};

use eframe::egui;
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, RuntimeAssetDir};

use super::{AssetBrowser, Editor, FileAction, ScriptEditor, ScriptFile};
use crate::editor::{entities::hierarchy_row_height, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum Kind {
    Luau,
    Rust,
    Wgsl,
}

impl Kind {
    pub(super) const ALL: [Self; 3] = [Self::Luau, Self::Rust, Self::Wgsl];

    pub(super) fn of(id: &AssetId) -> Self {
        if id.as_str().starts_with("script/") {
            Self::Luau
        } else if id.as_str().starts_with("shader/") {
            Self::Wgsl
        } else {
            Self::Rust
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Luau => "Luau",
            Self::Rust => "Rust",
            Self::Wgsl => "WGSL",
        }
    }

    fn sidebar_label(self) -> &'static str {
        if self == Self::Wgsl {
            "Surface Shaders (WGSL)"
        } else {
            self.name()
        }
    }

    fn location(self) -> &'static str {
        match self {
            Self::Luau => {
                "Luau sources live under assets/. The asset registry tracks their current paths."
            }
            Self::Rust => {
                "Rust scripts are project crates under source/rust/<name>/. Open the crate entry point or any .rs file under src/."
            }
            Self::Wgsl => "Project surface shaders live under assets/shader/.",
        }
    }

    fn color(self, ui: &egui::Ui) -> egui::Color32 {
        match self {
            Self::Luau => theme::accent(ui),
            Self::Rust => theme::unsaved(ui),
            Self::Wgsl => ui.visuals().hyperlink_color,
        }
    }
}

pub(super) fn project_path(path: &Path, root: Option<&Path>) -> String {
    let path = root
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    path.to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

#[derive(Default)]
pub(super) struct Catalog {
    generation: Option<u64>,
    root: Option<PathBuf>,
    sources: Vec<Source>,
}

struct Source {
    file: ScriptFile,
    path: String,
}

impl Catalog {
    #[cfg(feature = "wasm")]
    pub(super) fn invalidate(&mut self) {
        self.generation = None;
    }

    fn refresh(&mut self, assets: &AssetBrowser, root: Option<&Path>) {
        let generation = assets.script_revision().0;
        if self.generation == Some(generation) && self.root.as_deref() == root {
            return;
        }
        self.generation = Some(generation);
        self.root = root.map(Path::to_owned);
        let assets_dir = root.and_then(|root| RuntimeAssetDir::open(&root.join("assets")).ok());
        self.sources = assets
            .scripts()
            .iter()
            .filter_map(|id| {
                let path = match &assets_dir {
                    Some(dir) => format!("assets/{}", dir.relative_path(id).ok()?),
                    None => project_path(
                        &Path::new("assets").join(id.script_relative_path().ok()?),
                        None,
                    ),
                };
                Some(Source {
                    file: id.clone().into(),
                    path,
                })
            })
            .collect();
        self.sources
            .extend(assets.shaders().iter().filter_map(|id| {
                let path = assets_dir.as_ref()?.relative_path(id).ok()?;
                Some(Source {
                    file: id.clone().into(),
                    path: format!("assets/{path}"),
                })
            }));
        #[cfg(feature = "wasm")]
        if let Some(root) = root {
            for id in crate::editor::project_rust::sources::crate_candidates(root).flatten() {
                let Ok(entry) = crate::editor::project_rust::source_path(root, &id) else {
                    continue;
                };
                let Some(src) = entry.parent() else { continue };
                self.sources.push(Source {
                    file: id.clone().into(),
                    path: project_path(&entry, Some(root)),
                });
                if let Ok(modules) = crate::editor::project_rust::sources::list(root, &id) {
                    self.sources
                        .extend(modules.into_iter().map(|module| Source {
                            path: project_path(&src.join(&module), Some(root)),
                            file: ScriptFile {
                                id: id.clone(),
                                module: Some(module),
                            },
                        }));
                }
            }
        }
        self.sources.sort_unstable_by(|a, b| {
            (Kind::of(&a.file.id), &a.file.id, &a.file.module).cmp(&(
                Kind::of(&b.file.id),
                &b.file.id,
                &b.file.module,
            ))
        });
    }
}

impl Editor {
    pub(in crate::editor) fn refresh_project_search_scripts(&mut self) {
        self.script_editor.files.refresh(
            &self.assets,
            self.document
                .as_ref()
                .map(super::super::Document::project_root_identity),
        );
    }
}

struct FileRow<'a> {
    id: &'a AssetId,
    module: Option<&'a Path>,
    path: Cow<'a, str>,
    open: Option<usize>,
}

enum Row<'a> {
    Language(Kind),
    File(FileRow<'a>),
}

enum Action {
    Activate(usize),
    Open(ScriptFile),
    Close(usize),
}

impl ScriptEditor {
    fn file_rows(&self, root: Option<&Path>) -> Vec<Row<'_>> {
        let query = self.filter.trim().replace('\\', "/").to_ascii_lowercase();
        let mut open: HashMap<_, _> = self
            .documents
            .iter()
            .enumerate()
            .map(|(index, doc)| ((&doc.id, doc.module.as_deref()), index))
            .collect();
        let mut files: Vec<_> = self
            .files
            .sources
            .iter()
            .map(|source| {
                let id = &source.file.id;
                let module = source.file.module.as_deref();
                FileRow {
                    id,
                    module,
                    path: Cow::Borrowed(&source.path),
                    open: open.remove(&(id, module)),
                }
            })
            .collect();
        if !open.is_empty() {
            files.extend(open.into_iter().map(|((id, module), index)| FileRow {
                id,
                module,
                path: Cow::Owned(project_path(&self.documents[index].path, root)),
                open: Some(index),
            }));
            files.sort_unstable_by_key(|file| (Kind::of(file.id), file.id, file.module));
        }

        let mut rows = Vec::with_capacity(files.len() + Kind::ALL.len());
        let mut group = None;
        for file in files {
            let kind = Kind::of(file.id);
            if !query.is_empty() {
                let language = kind.sidebar_label().to_ascii_lowercase();
                let path = file.path.to_ascii_lowercase();
                if !query.split_whitespace().all(|word| {
                    file.id.as_str().contains(word)
                        || language.contains(word)
                        || path.contains(word)
                }) {
                    continue;
                }
            }
            if group != Some(kind) {
                rows.push(Row::Language(kind));
                group = Some(kind);
            }
            rows.push(Row::File(file));
        }
        rows
    }

    pub(in crate::editor) fn project_search_scripts(
        &self,
    ) -> impl Iterator<Item = (&ScriptFile, &str)> {
        self.files
            .sources
            .iter()
            .map(|source| (&source.file, source.path.as_str()))
    }

    pub(in crate::editor) fn search_buffers(
        &self,
        root: &Path,
    ) -> impl Iterator<Item = (ScriptFile, String, &str)> {
        self.documents.iter().filter_map(move |document| {
            document.path.strip_prefix(root).ok()?;
            Some((
                ScriptFile {
                    id: document.id.clone(),
                    module: document.module.clone(),
                },
                project_path(&document.path, Some(root)),
                document.text.as_str(),
            ))
        })
    }

    pub(super) fn show_files(
        &mut self,
        ui: &mut egui::Ui,
        assets: &AssetBrowser,
        root: Option<&Path>,
        session: &mut zeph_render::editing::EditSession,
    ) {
        let changed = ui
            .horizontal(|ui| {
                let width = (ui.available_width() - 32.0).max(24.0);
                let changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("Filter scripts")
                            .desired_width(width)
                            .char_limit(128),
                    )
                    .changed();
                if ui
                    .small_button("↻")
                    .on_hover_text("Refresh script files")
                    .clicked()
                {
                    self.files.generation = None;
                }
                changed
            })
            .inner;
        self.files.refresh(assets, root);
        let rows = self.file_rows(root);
        if rows.is_empty() {
            ui.weak(if self.filter.trim().is_empty() {
                "No project scripts"
            } else {
                "No matching scripts"
            });
            return;
        }
        ui.spacing_mut().scroll.floating = false;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("script-files")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0);
        if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let height = hierarchy_row_height(ui);
        let mut action = None;
        scroll.show_rows(ui, height, rows.len(), |ui, visible| {
            for row in &rows[visible] {
                let size = egui::vec2(ui.available_width(), height);
                match row {
                    Row::Language(kind) => {
                        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                        ui.painter().text(
                            egui::pos2(rect.left() + 6.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            kind.sidebar_label(),
                            egui::TextStyle::Button.resolve(ui.style()),
                            ui.visuals().weak_text_color(),
                        );
                        response.on_hover_text(kind.location());
                    }
                    Row::File(file) => {
                        let response = file_row(
                            ui,
                            size,
                            assets,
                            file,
                            file.open
                                .is_some_and(|index| self.documents[index].is_dirty()),
                            file.open.is_some() && self.active == file.open,
                        );
                        if let Some(index) = file.open {
                            response.context_menu(|ui| {
                                if ui.button("Close Script").clicked() {
                                    action = Some(Action::Close(index));
                                    ui.close();
                                }
                            });
                            if response.clicked() {
                                action = Some(Action::Activate(index));
                            }
                        } else if response.clicked() {
                            action = Some(Action::Open(ScriptFile {
                                id: file.id.clone(),
                                module: file.module.map(Path::to_owned),
                            }));
                        }
                    }
                }
            }
        });
        match action {
            Some(Action::Close(index)) => {
                self.request_file_action(assets, session, index, FileAction::Close)
            }
            Some(Action::Activate(index)) => self.activate(Some(index)),
            Some(Action::Open(file)) => {
                if let Err(error) = self.open_source(assets, file.id, file.module) {
                    self.error = Some(format!("Open Script: {error:#}"));
                }
            }
            None => {}
        }
    }
}

fn file_row(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    assets: &AssetBrowser,
    file: &FileRow<'_>,
    dirty: bool,
    selected: bool,
) -> egui::Response {
    let id = file.id;
    let name = id
        .as_str()
        .split_once('/')
        .map_or(id.as_str(), |(_, name)| name);
    let label = file.module.map_or(Cow::Borrowed(name), |module| {
        Cow::Owned(project_path(module, None))
    });
    let sense = if file.module.is_none() && Kind::of(id) != Kind::Wgsl {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::click()
    };
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("script-file", id, file.module)),
        sense,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label.as_ref(),
        )
    });
    if ui.is_rect_visible(rect) {
        let style = ui.style().interact_selectable(&response, selected);
        let painter = ui.painter().with_clip_rect(rect);
        if selected
            || response.hovered()
            || response.has_focus()
            || response.is_pointer_button_down_on()
        {
            painter.rect(
                rect,
                style.corner_radius,
                style.weak_bg_fill,
                style.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        let depth = file.module.map_or(0, |module| module.components().count());
        let indent = (depth as f32 * 12.0).min((rect.width() - 88.0).max(0.0));
        let center = egui::pos2(rect.left() + 14.0 + indent, rect.center().y);
        let kind = Kind::of(id);
        paint_file_icon(&painter, center, kind, kind.color(ui));
        let text_x = center.x + 10.0;
        let galley = egui::WidgetText::from(label.as_ref()).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (rect.right() - text_x - 15.0).max(0.0),
            egui::TextStyle::Button,
        );
        painter.galley(
            egui::pos2(text_x, center.y - galley.size().y * 0.5),
            galley,
            style.fg_stroke.color,
        );
        let status = egui::pos2(rect.right() - 8.0, center.y);
        if dirty {
            painter.circle_filled(status, 3.0, theme::unsaved(ui));
        } else if file.open.is_some() && !selected {
            painter.circle_stroke(
                status,
                2.5,
                egui::Stroke::new(1.0, ui.visuals().weak_text_color()),
            );
        }
    }
    if file.module.is_none()
        && response.drag_started_by(egui::PointerButton::Primary)
        && let Some(payload) = assets.script_drag_asset(id)
    {
        response.dnd_set_drag_payload(payload);
    }
    response.on_hover_text(if dirty {
        format!("{}\nUnsaved changes", file.path)
    } else if file.open.is_some() {
        format!("{}\nOpen script", file.path)
    } else {
        file.path.to_string()
    })
}

fn paint_file_icon(painter: &egui::Painter, center: egui::Pos2, kind: Kind, color: egui::Color32) {
    let point = |x, y| center + egui::vec2(x, y);
    let stroke = egui::Stroke::new(1.1, color);
    painter.add(egui::Shape::closed_line(
        vec![
            point(-4.5, -6.0),
            point(1.0, -6.0),
            point(4.5, -2.5),
            point(4.5, 6.0),
            point(-4.5, 6.0),
        ],
        stroke,
    ));
    painter.add(egui::Shape::line(
        vec![point(1.0, -6.0), point(1.0, -2.5), point(4.5, -2.5)],
        stroke,
    ));
    match kind {
        Kind::Luau => {
            painter.circle_filled(point(-1.0, 1.5), 1.5, color);
        }
        Kind::Rust => {
            painter.line_segment([point(-2.0, 0.0), point(2.0, 0.0)], stroke);
            painter.line_segment([point(-2.0, 2.7), point(2.0, 2.7)], stroke);
        }
        Kind::Wgsl => {
            painter.add(egui::Shape::closed_line(
                vec![
                    point(0.0, -0.5),
                    point(2.2, 1.7),
                    point(0.0, 3.9),
                    point(-2.2, 1.7),
                ],
                stroke,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    use super::*;

    #[test]
    fn wgsl_sources_are_visible_in_the_script_sidebar() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let shader_dir = project.path().join("assets/shader");
        fs::create_dir_all(&shader_dir)?;
        fs::write(
            shader_dir.join("ink.wgsl"),
            zeph_render::project_shaders::STARTER,
        )?;
        let mut assets = AssetBrowser::new(project.path());
        let start = Instant::now();
        while assets.is_busy() && start.elapsed() < Duration::from_secs(5) {
            assets.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut editor = ScriptEditor::default();
        editor.files.refresh(&assets, Some(project.path()));
        editor.filter = "wgsl ink".to_owned();
        let rows = editor.file_rows(Some(project.path()));
        let [Row::Language(Kind::Wgsl), Row::File(file)] = rows.as_slice() else {
            panic!("expected a WGSL section with the project's shader");
        };
        assert_eq!(file.id.as_str(), "shader/ink");
        assert_eq!(file.path, "assets/shader/ink.wgsl");
        Ok(())
    }
}
