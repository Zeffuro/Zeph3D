use std::{
    collections::HashSet,
    fs::File,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use egui_dock::{DockState, Node, NodeIndex, TabIndex, Tree};
use serde::{Deserialize, Serialize};
use zeph_editor::extensions::PanelId;

mod tabs;
pub(super) use tabs::{TabButtons, TabHistory};

const FILE_NAME: &str = ".zeph-editor-layout.json";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 16 * 1024;
// The dock tree uses heap indices. Keep the previous depth bound from unique built-in tabs.
const MAX_LAYOUT_DEPTH: usize = Panel::ALL.len() - 1;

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
    EditHistory,
    Console,
    Profiler,
    Preferences,
    ProjectSettings,
    SceneSettings,
    ExtensionTools,
    SourceControl,
    GitHistory,
    GitDiff,
    ScriptEditor,
    Plugin(PanelId),
}

impl Panel {
    pub const ALL: [Self; 20] = [
        Self::Viewport,
        Self::Hierarchy,
        Self::Project,
        Self::Assets,
        Self::Prefabs,
        Self::Export,
        Self::Input,
        Self::RuntimeUi,
        Self::Inspector,
        Self::EditHistory,
        Self::Console,
        Self::Profiler,
        Self::ProjectSettings,
        Self::SceneSettings,
        Self::Preferences,
        Self::ExtensionTools,
        Self::SourceControl,
        Self::GitHistory,
        Self::GitDiff,
        Self::ScriptEditor,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Viewport => "Viewport",
            Self::Hierarchy => "Hierarchy",
            Self::Project => "Scenes",
            Self::Assets => "Assets",
            Self::Prefabs => "Prefabs",
            Self::Export => "Export",
            Self::Input => "Input",
            Self::RuntimeUi => "Runtime UI",
            Self::Inspector => "Inspector",
            Self::EditHistory => "Edit History",
            Self::Console => "Console",
            Self::Profiler => "Profiler",
            Self::Preferences => "Editor Preferences",
            Self::ProjectSettings => "Project Settings",
            Self::SceneSettings => "Scene Settings",
            Self::ExtensionTools => "Plugin Tools",
            Self::SourceControl => "Commit",
            Self::GitHistory => "Git History",
            Self::GitDiff => "Git Diff",
            Self::ScriptEditor => "Scripts",
            Self::Plugin(_) => "Plugin Panel",
        }
    }
}

pub(super) struct Layout {
    pub docks: DockState<Panel>,
    pub tab_history: TabHistory,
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
        let mut layout = Self {
            docks,
            tab_history: TabHistory::default(),
            path,
            saved,
            file_invalid,
        };
        if layout.panel_visible(Panel::RuntimeUi) {
            let active = layout.panel_active(Panel::RuntimeUi);
            layout.set_panel_visible(Panel::Inspector, true);
            layout.set_panel_visible(Panel::RuntimeUi, false);
            if active {
                let _ = layout.activate_panel(Panel::Inspector);
            }
        }
        (layout, error)
    }

    pub fn reset(&mut self) {
        self.docks = default_docks();
        self.tab_history = TabHistory::default();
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

    pub fn plugin_panels(&self) -> impl Iterator<Item = PanelId> + '_ {
        self.docks.iter_all_tabs().filter_map(|(_, panel)| {
            if let Panel::Plugin(id) = *panel {
                Some(id)
            } else {
                None
            }
        })
    }

    pub(super) fn show_inspector_over_scene_settings(&mut self) -> Result<bool> {
        if !self.panel_active(Panel::SceneSettings) {
            return Ok(false);
        }
        let settings = self.docks.find_tab(&Panel::SceneSettings);
        let inspector = self.docks.find_tab(&Panel::Inspector);
        if !settings
            .zip(inspector)
            .is_some_and(|(settings, inspector)| settings.node_path() == inspector.node_path())
        {
            return Ok(false);
        }
        self.activate_panel(Panel::Inspector)?;
        Ok(true)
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
                    Panel::RuntimeUi | Panel::SceneSettings | Panel::EditHistory => {
                        self.docks.find_tab(&Panel::Inspector)
                    }
                    Panel::GitDiff => self
                        .docks
                        .find_tab(&Panel::Inspector)
                        .or_else(|| self.docks.find_tab(&Panel::RuntimeUi))
                        .or_else(|| self.docks.find_tab(&Panel::Export)),
                    Panel::ProjectSettings | Panel::Preferences | Panel::ScriptEditor => {
                        self.docks.find_tab(&Panel::Viewport)
                    }
                    Panel::SourceControl => self
                        .docks
                        .find_tab(&Panel::Hierarchy)
                        .or_else(|| self.docks.find_tab(&Panel::Assets)),
                    Panel::GitHistory => self
                        .docks
                        .find_tab(&Panel::SourceControl)
                        .or_else(|| self.docks.find_tab(&Panel::Hierarchy))
                        .or_else(|| self.docks.find_tab(&Panel::Viewport)),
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
        self.tab_history = TabHistory::default();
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
        current.validate()?;
        let mut bytes = serde_json::to_vec_pretty(&current)?;
        bytes.push(b'\n');
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "layout file is too large"
        );
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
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
    let [work, _] = tree.split_right(work, 0.78, vec![Panel::Inspector]);
    let [_, sidebar] = tree.split_left(work, 0.24, vec![Panel::Hierarchy, Panel::SourceControl]);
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
            root.validate(&mut HashSet::new(), 0)?;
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
    fn validate(&self, seen: &mut HashSet<Panel>, depth: usize) -> Result<()> {
        ensure!(
            depth <= MAX_LAYOUT_DEPTH,
            "layout splits are too deeply nested"
        );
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
                first.validate(seen, depth + 1)?;
                second.validate(seen, depth + 1)?;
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
            Node::Leaf(leaf) if leaf.tabs == [Panel::Hierarchy, Panel::SourceControl]
        ));
    }

    #[test]
    fn git_diff_opens_beside_inspector_and_commit_keeps_its_saved_identifier() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(root.path());
        assert!(!layout.panel_visible(Panel::GitDiff));
        layout.activate_panel(Panel::SourceControl)?;
        layout.activate_panel(Panel::GitDiff)?;
        assert_eq!(
            layout.docks.find_tab(&Panel::GitDiff).unwrap().node_path(),
            layout
                .docks
                .find_tab(&Panel::Inspector)
                .unwrap()
                .node_path()
        );
        assert!(layout.panel_active(Panel::SourceControl));
        assert!(layout.panel_active(Panel::GitDiff));
        assert_eq!(
            serde_json::to_value(Panel::SourceControl)?,
            "source_control"
        );
        Ok(())
    }

    #[test]
    fn edit_history_round_trips_as_an_active_dock_tab() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(root.path());
        assert!(!layout.panel_visible(Panel::EditHistory));
        layout.activate_panel(Panel::EditHistory)?;
        assert_eq!(serde_json::to_value(Panel::EditHistory)?, "edit_history");
        assert!(layout.save_if_changed()?);

        let (loaded, error) = Layout::load(root.path());
        assert!(error.is_none());
        assert!(loaded.panel_active(Panel::EditHistory));
        assert_eq!(loaded.snapshot()?, layout.snapshot()?);
        Ok(())
    }

    #[test]
    fn named_plugin_tabs_round_trip_in_separate_docks() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(root.path());
        let marker = PanelId::new("owner/marker").unwrap();
        let report = PanelId::new("other/report").unwrap();
        assert!(layout.plugin_panels().next().is_none());
        assert_eq!(
            serde_json::to_value(Panel::Plugin(marker))?,
            serde_json::json!({"plugin": "owner/marker"})
        );
        assert_eq!(
            serde_json::to_value(Panel::ExtensionTools)?,
            "extension_tools"
        );

        layout.activate_panel(Panel::ExtensionTools)?;
        layout.activate_panel(Panel::Plugin(marker))?;
        let inspector = layout.docks.find_tab(&Panel::Inspector).unwrap();
        layout.docks.main_surface_mut().split_below(
            inspector.node_path().node,
            0.6,
            vec![Panel::Plugin(report)],
        );
        assert!(layout.save_if_changed()?);

        let (mut loaded, error) = Layout::load(root.path());
        assert!(error.is_none());
        assert_eq!(loaded.snapshot()?, layout.snapshot()?);
        assert_eq!(
            loaded.plugin_panels().collect::<HashSet<_>>(),
            HashSet::from([marker, report])
        );
        assert!(loaded.panel_active(Panel::Plugin(marker)));
        assert!(loaded.panel_active(Panel::Plugin(report)));

        loaded.set_panel_visible(Panel::Plugin(marker), false);
        assert_eq!(loaded.plugin_panels().collect::<Vec<_>>(), [report]);
        assert!(loaded.panel_visible(Panel::ExtensionTools));
        assert!(loaded.panel_visible(Panel::Inspector));
        loaded.reset();
        assert!(loaded.plugin_panels().next().is_none());
        assert!(loaded.panel_active(Panel::Viewport));
        Ok(())
    }

    #[test]
    fn unique_plugin_ids_cannot_exceed_the_layout_depth_bound() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(root.path());
        let original = layout.snapshot()?;
        let mut node = serde_json::json!({"kind": "tabs", "panels": ["viewport"], "active": 0});
        for index in 0..=MAX_LAYOUT_DEPTH {
            node = serde_json::json!({
                "kind": "split", "axis": "vertical", "fraction": 0.5,
                "first": node,
                "second": {"kind": "tabs", "panels": [{"plugin": format!("owner/p{index}")}], "active": 0}
            });
        }
        let error = layout
            .apply_snapshot(serde_json::json!({"version": VERSION, "root": node}))
            .unwrap_err();
        assert!(error.to_string().contains("too deeply nested"));
        assert_eq!(layout.snapshot()?, original);
        Ok(())
    }

    #[test]
    fn oversized_plugin_layout_preserves_the_previous_file() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(root.path());
        layout.activate_panel(Panel::ExtensionTools)?;
        assert!(layout.save_if_changed()?);
        let previous = std::fs::read(&layout.path)?;
        let node = layout
            .docks
            .find_tab(&Panel::ExtensionTools)
            .unwrap()
            .node_path();
        for index in 0..512 {
            let id = PanelId::new(&format!("owner/p{index}")).unwrap();
            layout.docks[node].append_tab(Panel::Plugin(id));
        }
        assert!(
            layout
                .save_if_changed()
                .unwrap_err()
                .to_string()
                .contains("layout file is too large")
        );
        assert_eq!(std::fs::read(&layout.path)?, previous);
        Ok(())
    }

    #[test]
    fn viewport_pick_switches_only_scene_settings_sharing_the_inspector_dock() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(root.path());
        layout.activate_panel(Panel::SceneSettings)?;
        assert!(layout.show_inspector_over_scene_settings()?);
        assert!(layout.panel_active(Panel::Inspector));
        assert!(!layout.show_inspector_over_scene_settings()?);

        layout.activate_panel(Panel::EditHistory)?;
        assert!(!layout.show_inspector_over_scene_settings()?);
        assert!(layout.panel_active(Panel::EditHistory));

        layout.set_panel_visible(Panel::SceneSettings, false);
        let inspector = layout.docks.find_tab(&Panel::Inspector).unwrap();
        layout.docks.main_surface_mut().split_below(
            inspector.node_path().node,
            0.5,
            vec![Panel::SceneSettings],
        );
        assert!(layout.panel_active(Panel::SceneSettings));
        assert!(!layout.show_inspector_over_scene_settings()?);
        assert!(layout.panel_active(Panel::SceneSettings));
        assert!(layout.panel_active(Panel::EditHistory));
        Ok(())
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
