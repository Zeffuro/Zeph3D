use super::{DOCUMENTATION_URL, Destination, Panel, StateMachine, matches_words};
use crate::editor::{
    actions::{FRAME_SELECTION, PLAY_START, RUN_CURRENT_SCENE, TEST_UI},
    character::{MAKE_FINISH_MARKER, SET_CHARACTER},
    goal::{ADD_GOAL, ADD_GOAL_TRIGGER},
    lighting::SET_ENTITY_HDR,
    particles::SET_PARTICLE_EMITTER,
    terrain::SET_TERRAIN,
    ui_authoring::{
        CREATE_RUNTIME_UI, EDIT_RUNTIME_UI, SET_HUD_GAMEPLAY_LABEL, SET_RUNTIME_UI_STARTUP_PAGE,
    },
};

const GUIDE: &str = include_str!("../../../../../../docs/editor-help.md");

pub(super) struct Topic {
    pub(super) title: &'static str,
    keywords: &'static str,
    pub(super) destination: Option<Destination>,
    actions: &'static [&'static str],
    manual: Option<&'static str>,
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
            actions: &[],
            manual: None,
        }
    }

    const fn actions(mut self, actions: &'static [&'static str]) -> Self {
        self.actions = actions;
        self
    }

    const fn manual_section(mut self, section: &'static str) -> Self {
        self.manual = Some(section);
        self
    }

    pub(super) fn summary(&self) -> &'static str {
        GUIDE
            .split("\n## ")
            .filter_map(|section| section.split_once('\n'))
            .find_map(|(title, summary)| (title.trim_end() == self.title).then_some(summary.trim()))
            .unwrap_or_default()
    }

    pub(super) fn matches(&self, query: &str) -> bool {
        matches_words(
            &format!(
                "{} {} {} {}",
                self.title,
                self.keywords,
                self.summary(),
                self.actions.join(" ")
            ),
            query,
        )
    }

    pub(super) fn exact_action(&self, query: &str) -> bool {
        self.actions.contains(&query)
    }

    pub(super) fn manual_url(&self) -> String {
        if let Some(section) = self.manual {
            return format!("{DOCUMENTATION_URL}{section}");
        }
        let anchor: String = self
            .title
            .bytes()
            .filter_map(|byte| match byte {
                b' ' => Some('-'),
                b'-' | b'_' => Some(char::from(byte)),
                byte if byte.is_ascii_alphanumeric() => Some(char::from(byte.to_ascii_lowercase())),
                _ => None,
            })
            .collect();
        format!("{DOCUMENTATION_URL}editor-help.html#{anchor}")
    }
}

pub(super) const TOPICS: &[Topic] = &[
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
        "Create an entity",
        "node object gameobject light camera add child parent",
        Some(Destination::Panel(Panel::Hierarchy)),
    )
    .actions(&["create_entity"]),
    Topic::new(
        "Make a 3D prop fall",
        "falling float floats floating gravity crate physics rigid body collider drop",
        Some(Destination::AddRigidBody3d),
    ),
    Topic::new(
        "Navigate and edit the viewport",
        "orbit camera fly pan zoom move rotate scale gizmo",
        Some(Destination::Panel(Panel::Viewport)),
    )
    .actions(&[FRAME_SELECTION]),
    Topic::new(
        "Run commands in the Console",
        "terminal type command help action select entity play undo",
        Some(Destination::Panel(Panel::Console)),
    ),
    Topic::new(
        "Keep a Follow camera clear of walls",
        "camera collision collider layers obstacle shoulder spring arm probe occlusion",
        Some(Destination::Panel(Panel::Inspector)),
    ),
    Topic::new(
        "Import and place an asset",
        "model gltf glb texture image mesh drag drop",
        Some(Destination::Panel(Panel::Assets)),
    ),
    Topic::new(
        "Reimport a changed asset",
        "model mesh gltf glb texture image recook refresh update review changes batch dependencies",
        Some(Destination::SourceChanges),
    )
    .manual_section("editor.html#import-a-model-and-reuse-it"),
    Topic::new(
        "Reuse an imported model as a prefab",
        "make create save capture selection branch",
        Some(Destination::CapturePrefab),
    )
    .actions(&["capture_prefab"]),
    Topic::new(
        "Place and edit linked prefabs",
        "instantiate linked copies instances apply overrides",
        Some(Destination::Panel(Panel::Prefabs)),
    )
    .actions(&["instantiate_prefab", "apply_prefab_overrides"])
    .manual_section("editor.html#prefabs-and-recipes"),
    Topic::new(
        "Change the sky, lighting, or terrain",
        "skybox hdr panorama environment fog color grade landscape sculpt",
        Some(Destination::Panel(Panel::SceneSettings)),
    )
    .actions(&[SET_ENTITY_HDR, SET_TERRAIN]),
    Topic::new(
        "Paint a terrain path",
        "brush layer ground color surface dirt erase opacity",
        Some(Destination::Panel(Panel::Viewport)),
    )
    .manual_section("editor.html#paint-a-terrain-path"),
    Topic::new(
        "Build a title screen, menu, or HUD",
        "ui interface fullscreen full screen pause settings buttons pages overlay",
        Some(Destination::RuntimeUi),
    )
    .actions(&[CREATE_RUNTIME_UI, TEST_UI]),
    Topic::new(
        "Connect a trigger to a HUD label",
        "signal event enter exit interact score pickup gameplay variable",
        Some(Destination::TriggerEvents),
    ),
    Topic::new(
        "Bind a HUD label to a gameplay variable",
        "integer toggle text score script pickup runtime ui",
        Some(Destination::HudBinding),
    )
    .actions(&[
        SET_HUD_GAMEPLAY_LABEL,
        "set_gameplay_value",
        "set_game_variable",
    ]),
    Topic::new(
        "Play the Character Starter",
        "third person template checkpoint trigger course overlap follow camera",
        Some(Destination::Panel(Panel::SceneSettings)),
    )
    .actions(&[SET_CHARACTER, PLAY_START]),
    Topic::new(
        "Make a 3D character move",
        "blank player walking controllable model controller capsule collider solid ground",
        Some(Destination::Panel(Panel::Hierarchy)),
    ),
    Topic::new(
        "Make a camera follow a character",
        "third person behind player tracking chase follow target",
        Some(Destination::Panel(Panel::Hierarchy)),
    )
    .manual_section("editor.html#follow-a-target-or-animate-a-camera-path"),
    Topic::new(
        "Make a character walk and face movement",
        "locomotion walking animation facing backwards wrong direction model forward button",
        Some(Destination::Panel(Panel::Hierarchy)),
    )
    .manual_section("editor.html#set-up-idle-and-walk"),
    Topic::new(
        "Make a finish marker",
        "goal objective sensor finish status restart 2d 3d",
        Some(Destination::GoalSetup),
    )
    .actions(&[ADD_GOAL, ADD_GOAL_TRIGGER, MAKE_FINISH_MARKER])
    .manual_section("gameplay.html#make-a-finish-marker"),
    Topic::new(
        "Jump",
        "optional jumping disable enable no jump space character controller grounded",
        Some(Destination::Panel(Panel::Inspector)),
    )
    .manual_section("editor.html#compose-a-controllable-character"),
    Topic::new(
        "Author a Gameplay State Machine",
        "behavior states transition actions sensors timers variables prefab",
        Some(Destination::AddStateMachine(StateMachine::Gameplay)),
    )
    .manual_section("gameplay.html#author-gameplay-states-in-the-inspector"),
    Topic::new(
        "Move a 3D actor from gameplay states",
        "character motor 3d patrol direction box collider capsule xz sensor prefab",
        Some(Destination::Panel(Panel::Inspector)),
    )
    .manual_section("gameplay.html#move-a-3d-actor-from-gameplay-states"),
    Topic::new(
        "Use player input in gameplay states",
        "movement controls hold lock stop resume character motor 2d 3d",
        Some(Destination::Panel(Panel::Inspector)),
    ),
    Topic::new(
        "Author an Animation State Machine",
        "animator visual states transitions clips sprite skinned prefab shared graph clip bindings",
        Some(Destination::AddStateMachine(StateMachine::Animation)),
    )
    .manual_section("editor.html#author-animation-states"),
    Topic::new(
        "Make a button change a gameplay variable",
        "runtime ui menu action signal event press add integer toggle text",
        Some(Destination::Panel(Panel::SceneSettings)),
    )
    .actions(&["set_gameplay_ui_action"]),
    Topic::new(
        "Create another full-screen page",
        "duplicate reuse template controls credits runtime ui navigation",
        Some(Destination::RuntimeUi),
    )
    .actions(&[EDIT_RUNTIME_UI, SET_RUNTIME_UI_STARTUP_PAGE]),
    Topic::new(
        "Preview a particle emitter",
        "effects vfx checkpoint beacon emission scrub",
        Some(Destination::Panel(Panel::Inspector)),
    )
    .actions(&[SET_PARTICLE_EMITTER]),
    Topic::new(
        "Write a Luau script",
        "lua scripting code autocomplete syntax language server",
        Some(Destination::Panel(Panel::ScriptEditor)),
    ),
    Topic::new(
        "Write gameplay in Rust",
        "hot reload game component script wasmtime wasm cargo build diagnostics",
        Some(Destination::Panel(Panel::ScriptEditor)),
    ),
    Topic::new(
        "Map movement and controls",
        "input keybind rebind controller character wasd actions",
        Some(Destination::InputMap),
    )
    .actions(&["set_input_map"]),
    Topic::new(
        "Change player graphics settings",
        "quality dlss fsr xess frame rate fps render scale unlimited vsync fov",
        Some(Destination::Panel(Panel::ProjectSettings)),
    )
    .actions(&["set_project_settings", RUN_CURRENT_SCENE]),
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
    Topic::new(
        "Play and edit Paper Grove Trail",
        "example starter 2.5d 2d 3d mixed sprites billboard paper mario trees face camera upright",
        Some(Destination::PaperGroveProject),
    ),
];

#[cfg(test)]
#[test]
fn workflow_metadata_uses_existing_editor_actions_and_unique_manual_sections() {
    use crate::editor::actions::action_label;

    let mut sections = std::collections::HashSet::new();
    for topic in TOPICS {
        assert!(!topic.summary().is_empty(), "{}", topic.title);
        assert!(sections.insert(topic.manual_url()), "{}", topic.title);
        for id in topic.actions {
            assert!(action_label(id).is_some(), "{}: {id}", topic.title);
        }
    }
}

#[cfg(test)]
#[test]
fn character_jump_and_state_machine_workflows_are_searchable() {
    use super::Entry;

    let matches = |query| {
        let mut results = TOPICS
            .iter()
            .filter(|topic| topic.matches(query))
            .collect::<Vec<_>>();
        results.sort_by_key(|topic| !Entry::Workflow(topic).is_exact(query));
        results
    };
    assert_eq!(matches("jump")[0].title, "Jump");
    let inspector = Destination::Panel(Panel::Inspector);
    for (query, expected, destination) in [
        ("disable jumping", "Jump", inspector),
        (
            "gameplay state machine",
            "Author a Gameplay State Machine",
            Destination::AddStateMachine(StateMachine::Gameplay),
        ),
        (
            "3d motor",
            "Move a 3D actor from gameplay states",
            inspector,
        ),
        (
            "player input",
            "Use player input in gameplay states",
            inspector,
        ),
        (
            "animation state machine",
            "Author an Animation State Machine",
            Destination::AddStateMachine(StateMachine::Animation),
        ),
    ] {
        let results = matches(query);
        assert_eq!(results[0].title, expected);
        assert_eq!(results[0].destination, Some(destination));
    }
    assert_eq!(matches("state machine").len(), 4);
}
