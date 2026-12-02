use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
};

use eframe::egui;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_ui::{Document, Layer, Widget, WidgetId};

use crate::editor::Editor;
#[cfg(feature = "wasm")]
use crate::editor::project_rust::{self, sources};
use crate::editor::script_editor::ScriptFile;

const MAX_HITS: usize = 200;
const PREVIEW_BYTES: usize = 180;
#[cfg(feature = "wasm")]
const MAX_RUST_ENTRIES: usize = 100_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextScope {
    All,
    Scripts,
    Widgets,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TextTarget {
    Script {
        file: ScriptFile,
        line: usize,
    },
    Widget {
        scene: String,
        document: AssetId,
        widget: WidgetId,
        layer: Layer,
    },
}

pub(super) struct TextHit {
    pub target: TextTarget,
    pub location: String,
    pub preview: String,
}

#[derive(Default)]
pub(super) struct TextResults {
    pub hits: Vec<TextHit>,
    pub truncated: bool,
    pub skipped: usize,
}

#[derive(Default)]
pub(super) struct Corpus {
    project: Option<PathBuf>,
    indexed_scripts: Arc<[AssetId]>,
    indexed_shaders: Arc<[AssetId]>,
    open_scripts: Vec<OpenScript>,
    widgets: Vec<WidgetSource>,
}

struct OpenScript {
    file: ScriptFile,
    path: String,
    text: String,
}

struct WidgetSource {
    scene: String,
    title: String,
    id: AssetId,
    document: Document,
}

impl Corpus {
    pub(super) fn capture(editor: &Editor, scope: TextScope) -> Self {
        let project = editor
            .document
            .as_ref()
            .filter(|_| scope != TextScope::Widgets)
            .map(|document| document.project_root_identity().to_owned());
        let mut corpus = Self {
            project,
            ..Self::default()
        };
        if let Some(root) = &corpus.project {
            corpus.indexed_scripts.clone_from(editor.assets.scripts());
            corpus.indexed_shaders.clone_from(editor.assets.shaders());
            corpus
                .open_scripts
                .extend(
                    editor
                        .script_editor
                        .search_buffers(root)
                        .map(|(file, path, text)| OpenScript {
                            file,
                            path,
                            text: text.to_owned(),
                        }),
                );
        }
        if scope != TextScope::Scripts {
            let project = editor.session.project();
            let active = project
                .scenes
                .iter()
                .find(|scene| scene.id == editor.selected);
            let mut seen = HashSet::new();
            for scene in active.into_iter().chain(&project.scenes) {
                if let Some(id) = scene.runtime_ui_id()
                    && seen.insert(id)
                    && let Some(document) = project.runtime_ui(id)
                {
                    corpus.widgets.push(WidgetSource {
                        scene: scene.id.clone(),
                        title: scene.title.clone(),
                        id: id.clone(),
                        document: document.clone(),
                    });
                }
            }
        }
        corpus
    }

    fn search(self, query: &str, cancelled: &AtomicBool) -> TextResults {
        let mut search = Search {
            query: lower(query),
            cancelled,
            results: TextResults::default(),
        };
        if query.is_empty() || search.stopped() {
            return search.results;
        }

        let open: HashSet<_> = self
            .open_scripts
            .iter()
            .map(|script| &script.file)
            .collect();
        for script in &self.open_scripts {
            search.script(&script.file, &script.path, &script.text);
            if search.stopped() {
                return search.results;
            }
        }

        for widget in self.widgets {
            if search.stopped() {
                return search.results;
            }
            search.widgets(widget);
        }

        if let Some(root) = self.project.filter(|_| !search.stopped()) {
            if !self.indexed_scripts.is_empty() || !self.indexed_shaders.is_empty() {
                search.asset_sources(
                    &root,
                    self.indexed_scripts
                        .iter()
                        .chain(self.indexed_shaders.iter()),
                    &open,
                );
            }
            #[cfg(feature = "wasm")]
            search.rust(&root, &open);
        }
        search.results
    }
}

pub(super) struct SearchJob {
    cancelled: Arc<AtomicBool>,
    results: mpsc::Receiver<TextResults>,
}

impl SearchJob {
    pub(super) fn start(
        corpus: Corpus,
        query: String,
        ctx: egui::Context,
    ) -> std::io::Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let (sender, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("project-text-search".into())
            .spawn(move || {
                let result = corpus.search(&query, &worker_cancelled);
                if !worker_cancelled.load(Ordering::Relaxed) && sender.send(result).is_ok() {
                    ctx.request_repaint();
                }
            })?;
        Ok(Self { cancelled, results })
    }

    pub(super) fn poll(&self) -> Result<Option<TextResults>, TryRecvError> {
        match self.results.try_recv() {
            Ok(result) => Ok(Some(result)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl Drop for SearchJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

struct Search<'a> {
    query: String,
    cancelled: &'a AtomicBool,
    results: TextResults,
}

impl Search<'_> {
    fn stopped(&self) -> bool {
        self.results.truncated || self.cancelled.load(Ordering::Relaxed)
    }

    fn push(&mut self, hit: TextHit) {
        if self.results.hits.len() < MAX_HITS {
            self.results.hits.push(hit);
        } else {
            self.results.truncated = true;
        }
    }

    fn script(&mut self, file: &ScriptFile, path: &str, text: &str) {
        for (index, line) in text.lines().enumerate() {
            if self.stopped() {
                break;
            }
            if let Some(preview) = match_preview(line, &self.query) {
                let line = index + 1;
                self.push(TextHit {
                    target: TextTarget::Script {
                        file: file.clone(),
                        line,
                    },
                    location: format!("{path}:{line}"),
                    preview,
                });
            }
        }
    }

    fn widgets(&mut self, source: WidgetSource) {
        let result = source.document.visit_widgets(|node, layer| {
            if self.stopped()
                || matches!(
                    node.kind,
                    Widget::ChoiceList { .. } | Widget::Image | Widget::ProgressBar { .. }
                )
            {
                return;
            }
            if let Some(preview) = match_preview(&node.text, &self.query) {
                self.push(TextHit {
                    target: TextTarget::Widget {
                        scene: source.scene.clone(),
                        document: source.id.clone(),
                        widget: node.id,
                        layer,
                    },
                    location: format!("{} / {} / Widget {}", source.title, layer.as_str(), node.id),
                    preview,
                });
            }
        });
        if result.is_err() {
            self.results.skipped += 1;
        }
    }

    fn asset_sources<'a>(
        &mut self,
        root: &Path,
        ids: impl Iterator<Item = &'a AssetId>,
        open: &HashSet<&ScriptFile>,
    ) {
        let dir = RuntimeAssetDir::open(&root.join("assets"));
        for id in ids {
            if self.stopped() {
                break;
            }
            let file = ScriptFile::from(id.clone());
            if open.contains(&file) {
                continue;
            }
            let source = dir.as_ref().ok().and_then(|dir| {
                let path = dir.relative_path(id).ok()?;
                let text = if id.as_str().starts_with("shader/") {
                    dir.load_project_shader(id)
                } else {
                    dir.load_script(id)
                }
                .ok()?;
                Some((path, text))
            });
            if let Some((path, text)) = source {
                self.script(&file, &format!("assets/{path}"), &text);
            } else {
                self.results.skipped += 1;
            }
        }
    }

    #[cfg(feature = "wasm")]
    fn rust(&mut self, root: &Path, open: &HashSet<&ScriptFile>) {
        if self.stopped() {
            return;
        }
        let mut crates = Vec::new();
        let candidates = sources::crate_candidates(root);
        for (index, source) in candidates.enumerate() {
            if self.stopped() {
                return;
            }
            if index == MAX_RUST_ENTRIES {
                self.results.skipped += 1;
                break;
            }
            crates.extend(source);
        }
        crates.sort_unstable();
        for id in crates {
            if self.stopped() {
                break;
            }
            let Ok(modules) = sources::list(root, &id) else {
                continue;
            };
            for module in std::iter::once(None).chain(modules.into_iter().map(Some)) {
                if self.stopped() {
                    return;
                }
                let file = ScriptFile {
                    id: id.clone(),
                    module,
                };
                if !open.contains(&file) {
                    self.rust_file(root, &file);
                }
            }
        }
    }

    #[cfg(feature = "wasm")]
    fn rust_file(&mut self, root: &Path, file: &ScriptFile) {
        let path = match &file.module {
            Some(module) => sources::path(root, &file.id, module),
            None => project_rust::source_path(root, &file.id),
        };
        if let Ok(path) = path
            && let Ok(relative) = path.strip_prefix(root)
            && let Ok(text) = sources::read_source(&path)
        {
            let display = relative.to_string_lossy().replace('\\', "/");
            self.script(file, &display, &text);
        } else {
            self.results.skipped += 1;
        }
    }
}

fn lower(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars().flat_map(char::to_lowercase).collect()
    }
}

fn match_preview(text: &str, query: &str) -> Option<String> {
    let hit = lower(text).find(query)?;
    if text.len() <= PREVIEW_BYTES {
        return Some(text.trim().replace(['\r', '\n', '\t'], " "));
    }
    let mut folded = 0;
    let mut original = 0;
    for (byte, ch) in text.char_indices() {
        original = byte;
        folded += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if folded > hit {
            break;
        }
    }
    let start = text.floor_char_boundary(original.saturating_sub(PREVIEW_BYTES / 3));
    let end = text.floor_char_boundary((start + PREVIEW_BYTES).min(text.len()));
    Some(format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        text[start..end].trim().replace(['\r', '\n', '\t'], " "),
        if end < text.len() { "…" } else { "" },
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn project_text_prefers_buffers_and_reads_relocated_luau() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let assets = root.join("assets");
        fs::create_dir_all(assets.join("script"))?;
        let open = AssetId::parse("script/open")?;
        let moved = AssetId::parse("script/moved")?;
        let missing = AssetId::parse("script/missing")?;
        let shader = AssetId::parse("shader/outline")?;
        fs::write(assets.join("script/open.luau"), "-- OLD [score]")?;
        let mut registry = RuntimeAssetDir::open(&assets)?;
        registry.set_path(&moved, "moved.luau")?;
        registry.set_path(&shader, "line.wgsl")?;
        fs::write(assets.join("line.wgsl"), "// shader [score]")?;
        fs::write(
            assets.join(zeph_asset::RUNTIME_LOCATIONS_FILE),
            registry.encode()?,
        )?;
        fs::write(
            assets.join("moved.luau"),
            "-- initialize\r\n-- MOVED [score]",
        )?;

        let corpus = Corpus {
            project: Some(root),
            indexed_scripts: vec![open.clone(), moved.clone(), missing].into(),
            indexed_shaders: vec![shader.clone()].into(),
            open_scripts: vec![OpenScript {
                file: open.clone().into(),
                path: "assets/script/open.luau".into(),
                text: "-- BUFFER [score]".into(),
            }],
            ..Corpus::default()
        };
        let result = corpus.search("[SCORE]", &AtomicBool::new(false));
        assert_eq!(result.hits.len(), 3);
        assert_eq!(
            result.hits[0].target,
            TextTarget::Script {
                file: open.into(),
                line: 1,
            }
        );
        assert_eq!(result.hits[0].preview, "-- BUFFER [score]");
        assert_eq!(
            result.hits[1].target,
            TextTarget::Script {
                file: moved.into(),
                line: 2,
            }
        );
        assert_eq!(result.hits[1].location, "assets/moved.luau:2");
        assert_eq!(
            result.hits[2].target,
            TextTarget::Script {
                file: shader.into(),
                line: 1
            }
        );
        assert_eq!(result.hits[2].location, "assets/line.wgsl:1");
        assert_eq!(result.skipped, 1);
        Ok(())
    }

    #[cfg(feature = "wasm")]
    #[test]
    fn project_text_rust_draft_overrides_only_its_saved_module() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let src = root.join("source/rust/demo/src");
        fs::create_dir_all(src.join("nested"))?;
        fs::write(src.join("lib.rs"), "\n// entry find me")?;
        fs::write(src.join("nested/lib.rs"), "// old find me")?;
        fs::write(src.join("support.rs"), "// support find me")?;
        let id = AssetId::parse("plugin/demo")?;
        let draft = ScriptFile {
            id: id.clone(),
            module: Some(PathBuf::from("nested").join("lib.rs")),
        };
        let support = ScriptFile {
            id: id.clone(),
            module: Some("support.rs".into()),
        };
        let corpus = Corpus {
            project: Some(root),
            open_scripts: vec![OpenScript {
                file: draft.clone(),
                path: "source/rust/demo/src/nested/lib.rs".into(),
                text: "// header\r\n\r\n// draft find me".into(),
            }],
            ..Corpus::default()
        };
        let result = corpus.search("FIND ME", &AtomicBool::new(false));
        let expected = [
            (draft, 3, "nested/lib.rs:3"),
            (id.into(), 2, "lib.rs:2"),
            (support, 1, "support.rs:1"),
        ];
        assert_eq!(result.hits.len(), expected.len());
        for (hit, (file, line, location)) in result.hits.iter().zip(expected) {
            assert_eq!(hit.target, TextTarget::Script { file, line });
            assert_eq!(hit.location, format!("source/rust/demo/src/{location}"));
        }
        assert_eq!(result.hits[0].preview, "// draft find me");
        assert_eq!(result.skipped, 0);
        Ok(())
    }

    #[cfg(feature = "wasm")]
    #[test]
    fn project_text_searches_only_valid_bounded_rust_sources() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let src = root.join("source/rust/valid/src");
        fs::create_dir_all(&src)?;
        fs::write(src.join("lib.rs"), "// old find me")?;
        fs::write(src.join("notes.txt"), "// find me")?;
        fs::write(src.with_file_name("outside.rs"), "// find me")?;
        fs::write(src.join("bad.rs"), b"// find me\0")?;
        let mut source = vec![b' '; zeph_asset::MAX_SCRIPT_SOURCE_BYTES];
        source[..7].copy_from_slice(b"find me");
        fs::write(src.join("support.rs"), &source)?;
        source.push(b' ');
        fs::write(src.join("oversized.rs"), &source)?;
        let oversized = root.join("source/rust/oversized/src");
        fs::create_dir_all(&oversized)?;
        fs::write(oversized.join("lib.rs"), source)?;
        let corpus = Corpus {
            project: Some(root),
            open_scripts: vec![OpenScript {
                file: AssetId::parse("plugin/valid")?.into(),
                path: "source/rust/valid/src/lib.rs".into(),
                text: "// draft without a match".into(),
            }],
            ..Corpus::default()
        };
        let result = corpus.search("FIND ME", &AtomicBool::new(false));
        assert_eq!(result.hits.len(), 1);
        assert_eq!(
            result.hits[0].location,
            "source/rust/valid/src/support.rs:1"
        );
        assert_eq!(result.skipped, 3);
        Ok(())
    }

    #[test]
    fn project_text_reports_inherited_widget_page() -> anyhow::Result<()> {
        let id = AssetId::parse("ui/captions")?;
        let document = Document::from_json(
            br#"{
                "schema_version": 2,
                "nodes": [
                    {"id": 1, "layer": "settings", "kind": {"type": "panel"}},
                    {"id": 2, "parent": 1, "kind": {"type": "label"}, "text": "Contrast"}
                ]
            }"#,
        )?;
        let corpus = Corpus {
            widgets: vec![WidgetSource {
                scene: "lab".into(),
                title: "Lab".into(),
                id: id.clone(),
                document,
            }],
            ..Corpus::default()
        };
        let result = corpus.search("CONTRAST", &AtomicBool::new(false));
        assert_eq!(result.hits.len(), 1);
        assert_eq!(
            result.hits[0].target,
            TextTarget::Widget {
                scene: "lab".into(),
                document: id,
                widget: 2,
                layer: Layer::Settings,
            }
        );
        Ok(())
    }

    #[test]
    fn project_text_caps_actual_overflow_and_honors_cancellation() {
        let query = "search";
        let corpus = |lines: usize| Corpus {
            open_scripts: vec![OpenScript {
                file: AssetId::parse("script/search").unwrap().into(),
                path: "assets/script/search.luau".into(),
                text: "search\n".repeat(lines),
            }],
            ..Corpus::default()
        };
        let running = AtomicBool::new(false);
        let exact = corpus(MAX_HITS).search(query, &running);
        assert_eq!(exact.hits.len(), MAX_HITS);
        assert!(!exact.truncated);
        let capped = corpus(MAX_HITS + 1).search(query, &running);
        assert_eq!(capped.hits.len(), MAX_HITS);
        assert!(capped.truncated);
        running.store(true, Ordering::Relaxed);
        assert!(corpus(1).search(query, &running).hits.is_empty());
    }

    #[test]
    fn project_text_preview_keeps_unicode_matches_on_long_lines() {
        let text = format!("{}[Étage]{}", "🦊".repeat(80), "🦊".repeat(80));
        let preview = match_preview(&text, &lower("[éTAGE]")).unwrap();
        assert!(preview.contains("[Étage]"));
        assert!(preview.starts_with('…') && preview.ends_with('…'));
        assert!(preview.len() <= PREVIEW_BYTES + "……".len());
        assert!(match_preview(&text, &lower("[.*]")).is_none());
    }
}
