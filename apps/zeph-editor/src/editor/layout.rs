use std::{
    collections::HashSet,
    fs::File,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use egui_dock::{DockState, Node, NodeIndex, TabIndex, Tree};
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = ".zeph-editor-layout.json";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 16 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Panel {
    Viewport,
    Hierarchy,
    Project,
    Assets,
    Prefabs,
    Export,
    Input,
    RuntimeUi,
    Inspector,
    Console,
    Profiler,
    Preferences,
    ProjectSettings,
    SceneSettings,
    ExtensionTools,
}

impl Panel {
    pub const ALL: [Self; 15] = [
        Self::Viewport,
        Self::Hierarchy,
        Self::Project,
        Self::Assets,
        Self::Prefabs,
        Self::Export,
        Self::Input,
        Self::RuntimeUi,
        Self::Inspector,
        Self::Console,
        Self::Profiler,
        Self::ProjectSettings,
        Self::SceneSettings,
        Self::Preferences,
        Self::ExtensionTools,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Viewport => "Viewport",
            Self::Hierarchy => "Hierarchy",
            Self::Project => "Project",
            Self::Assets => "Assets",
            Self::Prefabs => "Prefabs",
            Self::Export => "Export",
            Self::Input => "Input",
            Self::RuntimeUi => "Runtime UI",
            Self::Inspector => "Inspector",
            Self::Console => "Console",
            Self::Profiler => "Profiler",
            Self::Preferences => "Editor Preferences",
            Self::ProjectSettings => "Project Settings",
            Self::SceneSettings => "Scene Settings",
            Self::ExtensionTools => "Extension panels",
        }
    }
}

pub(super) struct Layout {
    pub docks: DockState<Panel>,
    path: PathBuf,
    saved: Option<LayoutFile>,
    file_invalid: bool,
}

impl Layout {
    pub fn load(root: &Path) -> (Self, Option<anyhow::Error>) {
        let path = root.join(FILE_NAME);
        let (docks, error) = match LayoutFile::read(&path) {
            Ok(Some(file)) => (file.docks(), None),
            Ok(None) => (default_docks(), None),
            Err(error) => (default_docks(), Some(error)),
        };
        let saved = Some(LayoutFile::snapshot(&docks));
        let file_invalid = error.is_some();
        (
            Self {
                docks,
                path,
                saved,
                file_invalid,
            },
            error,
        )
    }

    pub fn reset(&mut self) {
        self.docks = default_docks();
        if self.file_invalid {
            self.saved = None;
        }
    }

    pub fn panel_visible(&self, panel: Panel) -> bool {
        self.docks.find_tab(&panel).is_some()
    }

    pub fn panel_active(&self, panel: Panel) -> bool {
        self.docks.find_tab(&panel).is_some_and(|path| {
            matches!(&self.docks[path.node_path()], Node::Leaf(leaf) if leaf.active == path.tab)
        })
    }

    pub fn activate_panel(&mut self, panel: Panel) -> Result<()> {
        self.set_panel_visible(panel, true);
        let path = self
            .docks
            .find_tab(&panel)
            .context("Panel is unavailable")?;
        self.docks
            .set_active_tab(path)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        Ok(())
    }

    pub fn set_panel_visible(&mut self, panel: Panel, visible: bool) {
        match (self.docks.find_tab(&panel), visible) {
            (Some(path), false) => {
                self.docks.remove_tab(path);
            }
            (None, true) => {
                let beside = match panel {
                    Panel::RuntimeUi | Panel::SceneSettings => {
                        self.docks.find_tab(&Panel::Inspector)
                    }
                    Panel::ProjectSettings | Panel::Preferences => {
                        self.docks.find_tab(&Panel::Viewport)
                    }
                    Panel::Project => self
                        .docks
                        .find_tab(&Panel::Assets)
                        .or_else(|| self.docks.find_tab(&Panel::Hierarchy)),
                    _ => None,
                };
                if let Some(beside) = beside {
                    self.docks[beside.node_path()].append_tab(panel);
                } else {
                    self.docks.push_to_focused_leaf(panel);
                }
            }
            _ => {}
        }
    }

    pub fn snapshot(&self) -> Result<serde_json::Value> {
        Ok(serde_json::to_value(LayoutFile::snapshot(&self.docks))?)
    }

    pub fn apply_snapshot(&mut self, data: serde_json::Value) -> Result<()> {
        let layout: LayoutFile = serde_json::from_value(data).context("Read layout settings")?;
        layout.validate()?;
        self.docks = layout.docks();
        if self.file_invalid {
            self.saved = None;
        }
        Ok(())
    }

    pub fn save_if_changed(&mut self) -> Result<bool> {
        let current = LayoutFile::snapshot(&self.docks);
        if self.saved.as_ref() == Some(&current) {
            return Ok(false);
        }
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut file, &current)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(&self.path)
            .with_context(|| format!("install layout {}", self.path.display()))?;
        self.saved = Some(current);
        self.file_invalid = false;
        Ok(true)
    }
}

fn default_docks() -> DockState<Panel> {
    let mut docks = DockState::new(vec![Panel::Viewport]);
    let tree = docks.main_surface_mut();
    let [work, _] = tree.split_below(
        NodeIndex::root(),
        0.88,
        vec![Panel::Console, Panel::Profiler],
    );
    let [work, _] = tree.split_right(
        work,
        0.78,
        vec![Panel::Inspector, Panel::Export, Panel::RuntimeUi],
    );
    let [_, sidebar] = tree.split_left(work, 0.24, vec![Panel::Hierarchy]);
    tree.split_below(
        sidebar,
        0.58,
        vec![Panel::Assets, Panel::Project, Panel::Prefabs],
    );
    docks
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct LayoutFile {
    version: u32,
    root: Option<LayoutNode>,
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum LayoutNode {
    Tabs {
        panels: Vec<Panel>,
        active: usize,
    },
    Split {
        axis: Axis,
        fraction: f32,
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
}

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Axis {
    Horizontal,
    Vertical,
}

impl LayoutFile {
    fn read(path: &Path) -> Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "layout file is too large"
        );
        let layout: Self = serde_json::from_slice(&bytes).context("read layout settings")?;
        layout.validate()?;
        Ok(Some(layout))
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "unsupported layout version {}",
            self.version
        );
        if let Some(root) = &self.root {
            root.validate(&mut HashSet::new())?;
        }
        Ok(())
    }

    fn snapshot(docks: &DockState<Panel>) -> Self {
        let tree = docks.main_surface();
        Self {
            version: VERSION,
            root: (!tree.is_empty())
                .then(|| LayoutNode::snapshot(tree, NodeIndex::root()))
                .flatten(),
        }
    }

    fn docks(&self) -> DockState<Panel> {
        let Some(root) = &self.root else {
            return DockState::new(Vec::new());
        };
        let mut docks = DockState::new(root.first_panels());
        root.place(docks.main_surface_mut(), NodeIndex::root());
        docks
    }
}

impl LayoutNode {
    fn validate(&self, seen: &mut HashSet<Panel>) -> Result<()> {
        match self {
            Self::Tabs { panels, active } => {
                ensure!(*active < panels.len(), "invalid active layout panel");
                ensure!(
                    panels.iter().all(|&panel| seen.insert(panel)),
                    "duplicate layout panel"
                );
            }
            Self::Split {
                fraction,
                first,
                second,
                ..
            } => {
                ensure!(
                    (0.0..=1.0).contains(fraction),
                    "invalid layout split fraction"
                );
                first.validate(seen)?;
                second.validate(seen)?;
            }
        }
        Ok(())
    }

    fn snapshot(tree: &Tree<Panel>, index: NodeIndex) -> Option<Self> {
        let node = &tree[index];
        match node {
            Node::Leaf(leaf) if !leaf.tabs.is_empty() => Some(Self::Tabs {
                panels: leaf.tabs.clone(),
                active: leaf.active.0.min(leaf.tabs.len() - 1),
            }),
            Node::Horizontal(split) | Node::Vertical(split) => {
                let first = Self::snapshot(tree, index.left());
                let second = Self::snapshot(tree, index.right());
                match (first, second) {
                    (Some(first), Some(second)) => Some(Self::Split {
                        axis: if node.is_horizontal() {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        },
                        fraction: split.fraction,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (first, second) => first.or(second),
                }
            }
            _ => None,
        }
    }

    fn first_panels(&self) -> Vec<Panel> {
        match self {
            Self::Tabs { panels, .. } => panels.clone(),
            Self::Split { first, .. } => first.first_panels(),
        }
    }

    fn place(&self, tree: &mut Tree<Panel>, index: NodeIndex) {
        match self {
            Self::Tabs { active, .. } => {
                tree.set_active_tab(index, TabIndex(*active))
                    .expect("validated layout panel");
            }
            Self::Split {
                axis,
                fraction,
                first,
                second,
            } => {
                let tabs = second.first_panels();
                let [left, right] = match axis {
                    Axis::Horizontal => tree.split_right(index, *fraction, tabs),
                    Axis::Vertical => tree.split_below(index, *fraction, tabs),
                };
                first.place(tree, left);
                second.place(tree, right);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layout_keeps_the_viewport_larger_than_the_sidebars() {
        let docks = default_docks();
        let tree = docks.main_surface();
        let work = NodeIndex::root().left();
        let Node::Horizontal(main) = &tree[work] else {
            panic!("expected inspector split");
        };
        let Node::Horizontal(sidebar) = &tree[work.left()] else {
            panic!("expected project split");
        };
        let viewport_fraction = main.fraction * (1.0 - sidebar.fraction);
        assert!(viewport_fraction > 0.5);
        assert!(
            matches!(&tree[work.left().right()], Node::Leaf(leaf) if leaf.tabs == [Panel::Viewport])
        );
        assert!(matches!(
            &tree[work.left().left().left()],
            Node::Leaf(leaf) if leaf.tabs == [Panel::Hierarchy]
        ));
    }

    #[test]
    fn layout_round_trip_preserves_splits_tab_order_and_active_panel() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, error) = Layout::load(root.path());
        assert!(error.is_none());
        assert!(!layout.save_if_changed()?);
        assert!(!layout.path.exists());
        let hierarchy = layout.docks.find_tab(&Panel::Hierarchy).unwrap();
        layout.docks.remove_tab(hierarchy);
        let viewport = layout.docks.find_tab(&Panel::Viewport).unwrap();
        layout
            .docks
            .set_focused_node_and_surface(viewport.node_path());
        layout.docks.push_to_focused_leaf(Panel::Hierarchy);
        let console = layout.docks.find_tab(&Panel::Console).unwrap();
        layout.docks.remove_tab(console);
        assert!(layout.save_if_changed()?);
        assert!(!layout.save_if_changed()?);
        let (loaded, error) = Layout::load(root.path());
        assert!(error.is_none());
        assert!(LayoutFile::snapshot(&loaded.docks) == LayoutFile::snapshot(&layout.docks));
        assert!(loaded.docks.find_tab(&Panel::Console).is_none());
        Ok(())
    }

    #[test]
    fn invalid_layout_falls_back_and_explicit_reset_can_repair_it() -> Result<()> {
        let root = tempfile::tempdir()?;
        for invalid in [
            br#"{"version":99,"root":null}"#.as_slice(),
            br#"{"version":1,"root":{"kind":"tabs","panels":["viewport","viewport"],"active":0}}"#,
            br#"{"version":1,"root":{"kind":"tabs","panels":["viewport"],"active":1}}"#,
            b"broken json",
        ] {
            let path = root.path().join(FILE_NAME);
            std::fs::write(&path, invalid)?;
            let (mut layout, error) = Layout::load(root.path());
            assert!(error.is_some());
            assert!(LayoutFile::snapshot(&layout.docks) == LayoutFile::snapshot(&default_docks()));
            assert!(!layout.save_if_changed()?);
            assert_eq!(std::fs::read(&path)?, invalid);
            layout.reset();
            assert!(layout.save_if_changed()?);
            assert!(!layout.save_if_changed()?);
            assert!(LayoutFile::read(&path)?.is_some());
        }
        Ok(())
    }
}
