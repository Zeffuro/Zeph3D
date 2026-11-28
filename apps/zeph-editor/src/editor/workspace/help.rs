use eframe::egui;

use super::{EditorApp, Panel};

const GUIDE: &str = include_str!("../../../../../docs/editor-help.md");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    Panel(Panel),
    RuntimeUi,
    InputMap,
    Shortcuts,
}

struct Topic {
    title: &'static str,
    keywords: &'static str,
    destination: Option<Destination>,
}

impl Topic {
    const fn new(
        title: &'static str,
        keywords: &'static str,
        destination: Option<Destination>,
    ) -> Self {
        Self {
            title,
            keywords,
            destination,
        }
    }

    fn summary(&self) -> &'static str {
        GUIDE
            .split("\n## ")
            .filter_map(|section| section.split_once('\n'))
            .find_map(|(title, summary)| (title.trim_end() == self.title).then_some(summary.trim()))
            .unwrap_or_default()
    }

    fn matches(&self, query: &str) -> bool {
        matches_words(
            &format!("{} {} {}", self.title, self.keywords, self.summary()),
            query,
        )
    }
}

const TOPICS: &[Topic] = &[
    Topic::new("Create or open a project", "new start folder recents", None),
    Topic::new(
        "Find editor docks",
        "dock docking panel panels tabs workspace layout missing hidden restore reset rearrange",
        None,
    ),
    Topic::new(
        "Customize keyboard shortcuts",
        "editor preferences hotkeys keybind shortcuts rebind remap bindings",
        Some(Destination::Shortcuts),
    ),
    Topic::new(
        "Play the Character Starter",
        "third person template checkpoint trigger course overlap follow camera",
        Some(Destination::Panel(Panel::SceneSettings)),
    ),
    Topic::new(
        "Create an entity",
        "node object gameobject light camera add child parent",
        Some(Destination::Panel(Panel::Hierarchy)),
    ),
    Topic::new(
        "Navigate and edit the viewport",
        "orbit camera fly pan zoom move rotate scale gizmo",
        Some(Destination::Panel(Panel::Viewport)),
    ),
    Topic::new(
        "Run commands in the Console",
        "terminal type command help action select entity play undo",
        Some(Destination::Panel(Panel::Console)),
    ),
    Topic::new(
        "Keep a Follow camera clear of walls",
        "camera collision obstacle shoulder spring arm probe occlusion",
        Some(Destination::Panel(Panel::Inspector)),
    ),
    Topic::new(
        "Import and place an asset",
        "model gltf glb texture image mesh drag drop",
        Some(Destination::Panel(Panel::Assets)),
    ),
    Topic::new(
        "Reuse an imported model as a prefab",
        "save branch linked copies instances apply overrides",
        Some(Destination::Panel(Panel::Prefabs)),
    ),
    Topic::new(
        "Change the sky, lighting, or terrain",
        "skybox hdr panorama environment fog color grade landscape sculpt",
        Some(Destination::Panel(Panel::SceneSettings)),
    ),
    Topic::new(
        "Build a title screen, menu, or HUD",
        "ui interface fullscreen full screen pause settings buttons pages overlay",
        Some(Destination::RuntimeUi),
    ),
    Topic::new(
        "Bind a HUD label to a gameplay variable",
        "integer toggle text score script pickup runtime ui",
        Some(Destination::RuntimeUi),
    ),
    Topic::new(
        "Connect a trigger to a HUD label",
        "signal event enter exit interact score pickup gameplay variable",
        Some(Destination::Panel(Panel::Inspector)),
    ),
    Topic::new(
        "Make a button change a gameplay variable",
        "runtime ui menu action signal event press add integer toggle text",
        Some(Destination::Panel(Panel::SceneSettings)),
    ),
    Topic::new(
        "Create another full-screen page",
        "duplicate reuse template controls credits runtime ui navigation",
        Some(Destination::RuntimeUi),
    ),
    Topic::new(
        "Preview a particle emitter",
        "effects vfx checkpoint beacon emission scrub",
        Some(Destination::Panel(Panel::Inspector)),
    ),
    Topic::new(
        "Write a Luau script",
        "lua scripting code autocomplete syntax language server",
        Some(Destination::Panel(Panel::ScriptEditor)),
    ),
    Topic::new(
        "Write gameplay in Rust",
        "hot reload game component native code fast abi",
        None,
    ),
    Topic::new(
        "Map movement and controls",
        "input keybind rebind controller character wasd actions",
        Some(Destination::InputMap),
    ),
    Topic::new(
        "Change player graphics settings",
        "quality dlss fsr xess frame rate fps render scale unlimited vsync fov",
        Some(Destination::Panel(Panel::ProjectSettings)),
    ),
    Topic::new(
        "Profile a slow scene",
        "performance gpu cpu fps lag stutter benchmark viewport",
        Some(Destination::Panel(Panel::Profiler)),
    ),
    Topic::new(
        "Commit project changes with Git",
        "source control version history diff stage github gitlab",
        Some(Destination::Panel(Panel::SourceControl)),
    ),
    Topic::new(
        "Export a standalone game",
        "release publish package build exe ship",
        Some(Destination::Panel(Panel::Export)),
    ),
];

#[derive(Clone, Copy)]
enum Entry {
    Workflow(&'static Topic),
    Panel(Panel, &'static str),
}

impl Entry {
    fn title(self) -> &'static str {
        match self {
            Self::Workflow(topic) => topic.title,
            Self::Panel(_, label) => label,
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Workflow(topic) => topic.summary(),
            Self::Panel(panel, _) => match panel {
                Panel::Viewport => "View the scene and move, rotate, or scale entities.",
                Panel::Hierarchy => {
                    "Find, select, and organize entities and UI widgets in the scene tree."
                }
                Panel::Inspector => {
                    "Edit the selected entity or widget's properties and components."
                }
                Panel::Assets => {
                    "Browse, import, and place the project's models, textures, and other assets."
                }
                Panel::Project => "Find and organize the project's scenes.",
                Panel::Prefabs => "Browse and place reusable entity branches.",
                Panel::SceneSettings => {
                    "Edit lighting, terrain, and other settings for the current scene."
                }
                Panel::Input => "Inspect gameplay input and controller state.",
                Panel::Console => "Read editor and gameplay logs, errors, and warnings.",
                Panel::Profiler => "Inspect frame times and rendering work.",
                Panel::EditHistory => {
                    "Browse edits and return to an earlier or later project state."
                }
                Panel::ScriptEditor => "Read and edit the project's Luau and Rust scripts.",
                Panel::SourceControl => "Review, stage, and commit changes with Git.",
                Panel::GitHistory => "Browse commits in the current repository.",
                Panel::GitDiff => "Review changes to the selected file.",
                Panel::ExtensionTools => "Open shared tools supplied by enabled editor plugins.",
                Panel::Plugin(_) => "Open a panel supplied by an enabled editor plugin.",
                Panel::Preferences => "Customize editor appearance, shortcuts, and extensions.",
                Panel::ProjectSettings => {
                    "Edit player settings, input bindings, and project defaults."
                }
                Panel::Export => "Validate and package a standalone game.",
                Panel::RuntimeUi => "Design and test the scene's runtime interface.",
            },
        }
    }

    fn matches(self, query: &str) -> bool {
        match self {
            Self::Workflow(topic) => topic.matches(query),
            Self::Panel(..) => matches_words(
                &format!(
                    "{} {} dock docks panel panels tab tabs window reveal hidden",
                    self.title(),
                    self.summary()
                ),
                query,
            ),
        }
    }

    fn destination(self) -> Option<Destination> {
        match self {
            Self::Workflow(topic) => topic.destination,
            Self::Panel(Panel::RuntimeUi, _) => Some(Destination::RuntimeUi),
            Self::Panel(panel, _) => Some(Destination::Panel(panel)),
        }
    }
}

fn matches_words(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

#[derive(Default)]
pub(super) struct Help {
    open: bool,
    focus_search: bool,
    query: String,
    selected: Option<usize>,
}

impl Help {
    pub(super) fn open(&mut self, ctx: &egui::Context) {
        self.open = true;
        self.focus_search = true;
        self.query.clear();
        self.selected = None;
        ctx.request_repaint();
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn shortcut(ui: &egui::Ui) -> bool {
        ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F1))
    }

    pub(super) fn show_projects(&mut self, ctx: &egui::Context) {
        self.show(ctx, false, false, std::iter::empty());
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        project_open: bool,
        extension_panels: bool,
        plugin_panels: impl Iterator<Item = (Panel, &'static str)>,
    ) -> Option<Destination> {
        if !self.open {
            return None;
        }
        let screen = ctx.content_rect().size();
        let modal = egui::Modal::new(egui::Id::new("zeph-editor-help")).show(ctx, |ui| {
            ui.set_width((screen.x - 56.0).clamp(200.0, 620.0));
            ui.heading("Find a workflow");
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search workflows and panels")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if search.changed() {
                self.selected = None;
            }
            let query = self.query.trim().to_lowercase();
            let panels = Panel::ALL
                .into_iter()
                .filter(|&panel| panel != Panel::ExtensionTools || extension_panels)
                .map(|panel| {
                    let label = if panel == Panel::RuntimeUi {
                        "UI Design"
                    } else {
                        panel.label()
                    };
                    (panel, label)
                })
                .chain(plugin_panels);
            let mut results = TOPICS
                .iter()
                .map(Entry::Workflow)
                .chain(panels.map(|(panel, label)| Entry::Panel(panel, label)))
                .enumerate()
                .filter(|(_, entry)| entry.matches(&query))
                .collect::<Vec<_>>();
            results.sort_by_key(|(_, entry)| !entry.title().eq_ignore_ascii_case(&query));
            self.selected = self
                .selected
                .filter(|selected| results.iter().any(|(index, _)| index == selected))
                .or_else(|| results.first().map(|(index, _)| *index));
            ui.add_space(6.0);
            let mut selected = self.selected;
            egui::ScrollArea::vertical()
                .id_salt("workflow-results")
                .max_height((screen.y * 0.30).max(85.0))
                .show(ui, |ui| {
                    if results.is_empty() {
                        ui.label("No workflows or panels match this search.");
                    }
                    for &(index, entry) in &results {
                        if ui
                            .selectable_label(selected == Some(index), entry.title())
                            .clicked()
                        {
                            selected = Some(index);
                        }
                    }
                });
            self.selected = selected;
            ui.separator();
            let entry = results
                .iter()
                .find_map(|&(index, entry)| (Some(index) == selected).then_some(entry));
            if let Some(entry) = entry {
                ui.strong(entry.title());
                ui.label(entry.summary());
            }
            let destination = entry.and_then(Entry::destination);
            if !project_open && destination.is_some() {
                ui.weak("Open or create a project to use this panel.");
            }
            ui.horizontal(|ui| {
                let mut open = None;
                if project_open && let Some(destination) = destination {
                    let text = match entry {
                        Some(Entry::Panel(_, label)) => format!("Open {label}"),
                        _ => destination.label(),
                    };
                    if ui.button(text).clicked() {
                        open = Some(destination);
                    }
                }
                (open, ui.button("Close").clicked())
            })
            .inner
        });
        let (destination, close) = modal.inner;
        if destination.is_some() || close || modal.should_close() {
            self.open = false;
        }
        destination
    }
}

impl Destination {
    fn label(self) -> String {
        let view = match self {
            Self::Panel(panel) => panel.label(),
            Self::RuntimeUi => "UI Design",
            Self::InputMap => "Input Map",
            Self::Shortcuts => "Keyboard Shortcuts",
        };
        format!("Open {view}")
    }
}

impl EditorApp {
    pub(super) fn show_help(&mut self, ctx: &egui::Context) {
        let extensions = &self.editor.extensions;
        let panels = extensions
            .dock_panels()
            .map(|(id, entry)| (Panel::Plugin(id), entry.label));
        let Some(destination) = self
            .help
            .show(ctx, true, extensions.has_shared_panels(), panels)
        else {
            return;
        };
        let result = match destination {
            Destination::Panel(panel) => self.open_tool(panel),
            Destination::RuntimeUi => self.open_runtime_ui_tool(None),
            Destination::InputMap => self.open_tool(Panel::ProjectSettings).map(|()| {
                self.editor.show_project_input_map();
            }),
            Destination::Shortcuts => self.open_shortcut_preferences(),
        };
        if let Err(error) = result {
            self.editor.error = Some(format!("{}: {error:#}", destination.label()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Editor;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
    use zeph_render::editing::EditSession;

    #[test]
    fn workflow_help_searches_bundled_topics_and_opens_the_matching_tool() {
        assert!(TOPICS.iter().all(|topic| !topic.summary().is_empty()));
        assert!(TOPICS.iter().any(|topic| topic.matches("fullscreen menu")));
        assert!(TOPICS.iter().any(|topic| topic.matches("hot reload")));
        assert!(TOPICS.iter().any(|topic| topic.matches("third person")));
        assert!(TOPICS[0].summary().contains("File > Close Project"));
        assert!(TOPICS.iter().all(|topic| !topic.summary().contains('→')));

        for (query, expected) in [
            ("WaSd movement", Destination::InputMap),
            ("KeYboard shortcuts", Destination::Shortcuts),
        ] {
            check_workflow_destination(query, expected);
        }
    }

    fn check_workflow_destination(query: &str, expected: Destination) {
        let context = egui::Context::default();
        let mut help = Help::default();
        let mut destination = None;
        let mut frame = |events, project_open| {
            context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 620.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if Help::shortcut(ui) {
                        help.open(ui.ctx());
                    }
                    destination = help.show(ui.ctx(), project_open, false, std::iter::empty());
                },
            )
        };
        let key = Event::Key {
            key: Key::F1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(vec![key], true);
        frame(vec![], true);
        let open_label = expected.label();
        let find_open = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == open_label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
        };
        let projects = frame(vec![Event::Text(query.into())], false);
        assert!(find_open(&projects).is_none());
        frame(vec![], true);
        let editor = frame(vec![], true);
        let pos = find_open(&editor).expect("search offers the destination in a project");
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)], true);
        frame(vec![button(false)], true);
        assert_eq!(destination, Some(expected));
        assert!(!help.is_open());
    }

    #[test]
    fn workflow_help_finds_and_reopens_a_hidden_dock() -> anyhow::Result<()> {
        let session = EditSession::read_manifest(
            &br#"{
                "version":1,"title":"Docks","default_scene":"main",
                "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
            }"#[..],
        )?;
        let root = tempfile::tempdir()?;
        let editor = Editor::from_session(session, root.path(), None);
        let mut app = EditorApp::from_editor(editor, root.path(), None);
        app.set_panel_visible(Panel::Inspector, false)?;
        let context = egui::Context::default();
        app.help.open(&context);

        let find_open = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Open Inspector" => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
        };
        let mut frame = |events, launcher| {
            context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 620.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if launcher {
                        app.help.show_projects(ui.ctx());
                    } else {
                        app.show_help(ui.ctx());
                    }
                },
            )
        };
        frame(vec![], true);
        frame(vec![], true);
        assert!(find_open(&frame(vec![Event::Text("Inspector".into())], true)).is_none());
        frame(vec![], false);
        let pos = find_open(&frame(vec![], false)).expect("search offers the Inspector dock");
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)], false);
        frame(vec![button(false)], false);
        assert!(app.layout.panel_active(Panel::Inspector));
        assert!(!app.help.is_open());
        Ok(())
    }
}
