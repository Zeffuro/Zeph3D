use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, RuntimeAssetDir, Texture, runtime_relative_path};
use zeph_input::{Action, ActionMap};
#[cfg(test)]
use zeph_input::{Context as InputContext, Control, Key};
use zeph_rhi::{Extent, MAX_VERTICES, Vertex};
use zeph_ui::{Document, Layer, MAX_DOCUMENT_BYTES, Widget, WidgetId, menu::Menu};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneUiAction<'a> {
    Start(&'a str),
    Quit,
}

impl<'a> SceneUiAction<'a> {
    pub fn from_id(id: &'a str) -> Option<Self> {
        if id == "scene/quit" {
            Some(Self::Quit)
        } else {
            Some(Self::Start(id.strip_prefix("scene/start/")?))
        }
    }

    pub const fn available_on(self, layer: Layer) -> bool {
        matches!(layer, Layer::Pause | Layer::Named(_))
    }

    pub fn active(id: &'a str, source: Layer, current: Layer) -> Option<Self> {
        let action = Self::from_id(id)?;
        (source == current && action.available_on(source)).then_some(action)
    }
}

mod attachments;
mod button_actions;
mod gameplay_actions;
mod gameplay_labels;
mod gameplay_visibility;
mod input_hints;
use input_hints::action_hint;
pub(crate) mod images;
mod player_controls;
pub use player_controls::PlayerControls;
pub(crate) mod progress;
mod script_widgets;
pub use attachments::RuntimeUiMode;
pub(crate) use button_actions::validate_action_lists;
pub use button_actions::{UiButtonAction, WidgetUiOperation};
pub use gameplay_actions::GameplayUiAction;
pub(crate) use gameplay_actions::is_gameplay_action;
pub(crate) use gameplay_labels::GameplayLabel;
pub use gameplay_labels::HudGameplayLabelBinding;
pub(crate) use gameplay_visibility::GameplayVisibility;
pub use gameplay_visibility::GameplayVisibilityBinding;
pub use script_widgets::valid_script_widget_name;
pub(crate) mod item_lists;
mod labels;
mod paint;
mod text_effects;
pub(crate) mod typefaces;

const FONT_GRID: [u32; 2] = [16, 8];
const FONT_CELL: u32 = 8;

pub(super) fn is_shaped_glyph(v: f32) -> bool {
    // The shaped atlas stores the legacy bitmap font above the outline glyphs.
    v >= (FONT_GRID[1] * FONT_CELL) as f32 / zeph_text::ATLAS_SIZE[1] as f32
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UiRoot {
    document: AssetId,
    font: AssetId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) startup_page: Option<Layer>,
    #[serde(default, skip_serializing_if = "is_false")]
    shaped_font: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) player_settings: Option<PlayerSettingsLabels>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) player_controls: Option<PlayerControls>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trial_hud: Option<TrialHud>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lane_hud: Option<TrialHud>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duel_hud: Option<TrialHud>,
    #[serde(
        default,
        alias = "integer_labels",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) gameplay_labels: Vec<GameplayLabel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) gameplay_visibility: Vec<GameplayVisibility>,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub(crate) script_widgets: BTreeMap<String, WidgetId>,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub(crate) gameplay_actions: BTreeMap<String, GameplayUiAction>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TrialHud {
    heading: WidgetId,
    status: WidgetId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    controls: Option<WidgetId>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerSettingsLabels {
    pub detail: WidgetId,
    pub status: WidgetId,
    pub confirmation: WidgetId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<WidgetId>,
}

impl PlayerSettingsLabels {
    pub(super) fn validate(self, document: &Document) -> Result<()> {
        let ids = [self.detail, self.status, self.confirmation];
        ensure!(
            ids[0] != ids[1]
                && ids[0] != ids[2]
                && ids[1] != ids[2]
                && self.preset.is_none_or(|id| !ids.contains(&id)),
            "settings labels must be distinct"
        );
        for id in ids.into_iter().chain(self.preset) {
            ensure!(
                document.nodes.iter().any(|node| node.id == id
                    && matches!(node.kind, Widget::Label | Widget::ShapedLabel { .. })),
                "settings label {id} is missing"
            );
        }
        Ok(())
    }
}

impl UiRoot {
    pub(crate) fn authored(document: AssetId, font: AssetId) -> Self {
        Self {
            document,
            font,
            startup_page: None,
            shaped_font: true,
            player_settings: None,
            player_controls: None,
            trial_hud: None,
            lane_hud: None,
            duel_hud: None,
            gameplay_labels: Vec::new(),
            gameplay_visibility: Vec::new(),
            script_widgets: BTreeMap::new(),
            gameplay_actions: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        runtime_ui_relative_path(&self.document)?;
        ensure!(
            self.font.as_str().starts_with("texture/"),
            "runtime UI font {} must start with texture/",
            self.font
        );
        if let Some(controls) = self.player_controls {
            controls.validate_reference()?;
        }
        let huds = [self.trial_hud, self.lane_hud, self.duel_hud];
        ensure!(
            huds.into_iter().flatten().count() <= 1,
            "scene has multiple combat HUDs"
        );
        if let Some((hud, kind)) = self.combat_hud() {
            ensure!(
                hud.heading != 0
                    && hud.status != 0
                    && hud.heading != hud.status
                    && hud
                        .controls
                        .is_none_or(|id| id != 0 && id != hud.heading && id != hud.status),
                "{kind} HUD requires distinct nonzero widget IDs"
            );
        }
        Ok(())
    }

    pub(crate) fn validate_gameplay_actions(
        &self,
        values: &BTreeMap<String, crate::GameplayValue>,
    ) -> Result<()> {
        gameplay_actions::validate(&self.gameplay_actions, values)
    }

    pub(crate) fn validate_gameplay_bindings(
        &self,
        values: &BTreeMap<String, crate::GameplayValue>,
    ) -> Result<()> {
        self.validate_gameplay_variables(values)?;
        self.validate_gameplay_visibility(values)?;
        self.validate_gameplay_actions(values)
    }

    pub(crate) fn validate_gameplay_widgets(&self, document: &Document) -> Result<()> {
        self.validate_gameplay_label_widgets(document)?;
        self.validate_gameplay_visibility_widgets(document)?;
        script_widgets::validate(&self.script_widgets, document)
    }

    pub fn document(&self) -> &AssetId {
        &self.document
    }

    pub fn font(&self) -> &AssetId {
        &self.font
    }

    pub fn shaped_font(&self) -> bool {
        self.shaped_font
    }

    pub fn trial_hud(&self) -> Option<TrialHud> {
        self.trial_hud
    }

    pub fn lane_hud(&self) -> Option<TrialHud> {
        self.lane_hud
    }

    pub fn duel_hud(&self) -> Option<TrialHud> {
        self.duel_hud
    }

    pub fn combat_hud(&self) -> Option<(TrialHud, &'static str)> {
        self.trial_hud
            .map(|hud| (hud, "trial"))
            .or(self.lane_hud.map(|hud| (hud, "lane")))
            .or(self.duel_hud.map(|hud| (hud, "duel")))
    }

    pub fn bound_hud(&self, scene: &crate::EntityScene) -> Option<TrialHud> {
        if scene.duel.is_some() {
            self.duel_hud
        } else if scene
            .navigation
            .as_ref()
            .is_some_and(|board| board.lane.is_some())
        {
            self.lane_hud
        } else if crate::project_meshes::scene_has_trial(scene) {
            self.trial_hud
        } else {
            None
        }
    }
}

impl TrialHud {
    pub(super) fn validate(&self, document: &Document, kind: &str) -> Result<()> {
        let find = |id| document.nodes.iter().find(|node| node.id == id);
        for id in self.labels() {
            let node = find(id).with_context(|| format!("{kind} HUD label {id} is missing"))?;
            ensure!(
                matches!(node.kind, Widget::Label),
                "{kind} HUD widget {id} must be a label"
            );
            let mut root = node;
            while let Some(parent) = root.parent {
                root = find(parent).context("combat HUD label has a missing parent")?;
            }
            ensure!(
                root.layer.unwrap_or_default() == Layer::Hud,
                "{kind} HUD label {id} must be on the HUD layer"
            );
        }
        Ok(())
    }

    fn labels(self) -> impl Iterator<Item = WidgetId> {
        [Some(self.heading), Some(self.status), self.controls]
            .into_iter()
            .flatten()
    }

    fn glyph_reserve(self, id: WidgetId) -> usize {
        if id == self.heading {
            15
        } else if id == self.status || self.controls == Some(id) {
            64
        } else {
            0
        }
    }
}

pub fn runtime_ui_relative_path(id: &AssetId) -> Result<PathBuf> {
    ensure!(
        id.as_str().starts_with("ui/"),
        "runtime UI document asset ID {id} must start with ui/"
    );
    runtime_relative_path(id)
}

pub fn read_runtime_ui_asset(project: &Path, id: &AssetId) -> Result<Vec<u8>> {
    read_runtime_ui_asset_in(&RuntimeAssetDir::open(&project.join("assets"))?, id)
}

pub fn read_runtime_ui_asset_in(assets: &RuntimeAssetDir, id: &AssetId) -> Result<Vec<u8>> {
    runtime_ui_relative_path(id)?;
    let resolved = assets.require(id)?;
    let file = File::open(&resolved).with_context(|| format!("open runtime UI document {id}"))?;
    ensure!(
        file.metadata()?.len() <= MAX_DOCUMENT_BYTES as u64,
        "runtime UI document {id} exceeds the asset size limit"
    );
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_DOCUMENT_BYTES,
        "runtime UI document {id} exceeds the asset size limit"
    );
    Ok(bytes)
}

pub(super) fn load_document(project: &Path, id: &AssetId) -> Result<Document> {
    load_document_in(&RuntimeAssetDir::open(&project.join("assets"))?, id)
}

pub(super) fn load_document_in(assets: &RuntimeAssetDir, id: &AssetId) -> Result<Document> {
    let bytes = read_runtime_ui_asset_in(assets, id)?;
    let document = Document::from_json(&bytes)
        .with_context(|| format!("validate runtime UI document {id}"))?;
    validate_document(id, &document)?;
    Ok(document)
}

impl crate::Project {
    pub fn load_runtime_ui_sources(&mut self, assets: &RuntimeAssetDir) -> Result<()> {
        self.ui_documents = self
            .runtime_ui_source_ids()
            .map(|id| Ok((id.clone(), load_document_in(assets, id)?)))
            .collect::<Result<_>>()?;
        Ok(())
    }

    pub(crate) fn ui_image_textures(&self) -> impl Iterator<Item = &AssetId> {
        self.runtime_ui_asset_ids()
            .filter_map(|id| self.runtime_ui(id))
            .flat_map(Document::image_textures)
    }

    pub fn button_sound_asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.runtime_ui_asset_ids()
            .filter_map(|id| self.runtime_ui(id))
            .flat_map(Document::button_sound_ids)
    }

    pub fn button_sound_path(&self, id: &AssetId) -> Option<&Path> {
        self.button_sound_paths.get(id).map(PathBuf::as_path)
    }
}

pub(crate) fn load_button_sound_paths<'a>(
    assets: &RuntimeAssetDir,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<std::collections::HashMap<AssetId, PathBuf>> {
    let mut paths = std::collections::HashMap::new();
    for id in ids {
        if !paths.contains_key(id) {
            let path = assets
                .load_audio_cue_path(id)
                .with_context(|| format!("button sound {id}"))?;
            paths.insert(id.clone(), path);
        }
    }
    Ok(paths)
}

pub(super) fn validate_menu_actions(
    document: &Document,
    map: &zeph_input::ActionMap,
) -> Result<()> {
    for node in &document.nodes {
        if let Some(name) = node.menu_action.as_deref() {
            ensure!(
                map.named_actions.contains(name),
                "UI widget {} needs Input Map action {name:?}",
                node.id
            );
        }
    }
    Ok(())
}

pub(super) fn validate_document(id: &AssetId, document: &Document) -> Result<()> {
    Menu::validate_document(document).with_context(|| format!("validate runtime menu {id}"))?;
    validate_world_budget(document, crate::input_workshop::VERTICES, None, None)
        .with_context(|| format!("validate runtime UI document {id}"))?;
    Ok(())
}

pub(super) fn validate_world_budget(
    document: &Document,
    world_vertices: usize,
    combat: Option<TrialHud>,
    ui: Option<(&UiRoot, &BTreeMap<String, crate::GameplayValue>)>,
) -> Result<()> {
    paint::validate_budget(document, world_vertices, |id| {
        combat
            .map_or(0, |labels| labels.glyph_reserve(id))
            .max(ui.map_or(0, |(ui, values)| ui.gameplay_glyph_reserve(id, values)))
    })
}

pub(super) fn validate_font(font: &AssetId, dimensions: [u32; 2], shaped: bool) -> Result<()> {
    let expected = if shaped {
        zeph_text::ATLAS_SIZE
    } else {
        FONT_GRID.map(|cells| cells * FONT_CELL)
    };
    ensure!(
        dimensions == expected,
        "runtime UI font {font} expects {}x{}, but texture is {}x{}",
        expected[0],
        expected[1],
        dimensions[0],
        dimensions[1]
    );
    Ok(())
}

pub(super) struct RuntimeUi {
    pub menu: Menu,
    cached: Option<(Extent, u64, usize)>,
    opaque: Vec<Vertex>,
    glyphs: Vec<Vertex>,
    text_effects: bool,
    labels: labels::Labels,
    images: images::Paint,
    combat_heading: Option<String>,
    combat_restart: String,
    trial_status: Option<TrialReadout>,
    lane_status: Option<LaneReadout>,
    duel_status: Option<crate::presenter::DuelReadout>,
    gameplay_values: HashMap<WidgetId, crate::GameplayValue>,
    gameplay_actions: BTreeMap<String, GameplayUiAction>,
    ui_button_actions: bool,
    gameplay_visibility: gameplay_visibility::Visibility,
    script_widgets: script_widgets::ScriptWidgets,
    item_lists: item_lists::Bindings,
    preview_text: Option<(WidgetId, String)>,
    progress: progress::Values,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TrialReadout {
    health: u16,
    remaining: usize,
    won: bool,
    lost: bool,
    ready: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LaneReadout {
    phase: crate::LanePhase,
    health: u16,
    energy: u16,
    objective: u16,
    ready: bool,
}

impl RuntimeUi {
    #[cfg(test)]
    pub fn new(
        document: Document,
        textures: &HashMap<AssetId, Texture>,
        shaped_font: bool,
    ) -> Result<Self> {
        Self::with_typefaces(document, textures, &HashMap::new(), shaped_font)
    }

    pub fn with_typefaces(
        document: Document,
        textures: &HashMap<AssetId, Texture>,
        typefaces: &HashMap<AssetId, std::sync::Arc<typefaces::LoadedTypeface>>,
        shaped_font: bool,
    ) -> Result<Self> {
        let mut menu = Menu::new(document)?;
        let document = menu.ui().document();
        let images = images::Paint::new(document, textures, typefaces)?;
        let labels = labels::Labels::new(shaped_font, document, typefaces);
        let progress = progress::Values::from_document(document);
        let item_lists = item_lists::Bindings::from_document(document);
        let text_effects = document
            .nodes
            .iter()
            .any(|node| node.text_effects.draw_layers() > 1);
        if shaped_font {
            let entry_typeface = document
                .nodes
                .iter()
                .find(|node| node.kind == zeph_ui::Widget::TextEntry)
                .and_then(|node| node.typeface.as_ref())
                .map(|id| (id.clone(), std::sync::Arc::clone(&typefaces[id].layout)));
            menu.enable_unicode_entry();
            if let Some((id, typeface)) = entry_typeface {
                menu.set_entry_typeface(id, typeface);
            }
        }
        Ok(Self {
            menu,
            cached: None,
            opaque: Vec::new(),
            glyphs: Vec::new(),
            text_effects,
            labels,
            images,
            combat_heading: None,
            combat_restart: String::new(),
            trial_status: None,
            lane_status: None,
            duel_status: None,
            gameplay_values: HashMap::new(),
            gameplay_actions: BTreeMap::new(),
            gameplay_visibility: gameplay_visibility::Visibility::default(),
            ui_button_actions: false,
            script_widgets: script_widgets::ScriptWidgets::default(),
            item_lists,
            preview_text: None,
            progress,
        })
    }

    pub fn sync_progress_bars(&mut self, runtime: Option<&zeph_scene::Runtime>) {
        if self
            .progress
            .sync(runtime, self.menu.is_authoring_preview())
        {
            self.cached = None;
        }
    }

    pub(super) fn bind_gameplay_visibility(
        &mut self,
        bindings: &[GameplayVisibility],
        runtime: Option<&zeph_scene::Runtime>,
    ) {
        self.gameplay_visibility = gameplay_visibility::Visibility::new(bindings);
        self.sync_gameplay_state(runtime);
    }

    pub(super) fn needs_immediate_ui_dispatch(&self) -> bool {
        self.gameplay_visibility.is_bound() || self.ui_button_actions
    }

    pub(super) fn bind_script_widgets(
        &mut self,
        targets: &BTreeMap<String, WidgetId>,
        runtime: &mut zeph_scene::Runtime,
    ) -> Result<()> {
        self.script_widgets.bind(targets, &mut self.menu, runtime)
    }

    pub(super) fn sync_gameplay_state(&mut self, runtime: Option<&zeph_scene::Runtime>) {
        self.gameplay_visibility.sync(&mut self.menu, runtime);
        self.script_widgets.sync(&mut self.menu, runtime);
        if !self.item_lists.is_empty() {
            let values = runtime.and_then(zeph_scene::Runtime::gameplay_values);
            self.item_lists.sync(&mut self.menu, values.as_deref());
        }
    }

    pub(super) fn preview_item_lists(&mut self, values: &BTreeMap<String, crate::GameplayValue>) {
        self.item_lists.sync(&mut self.menu, Some(values));
    }

    pub(super) fn dispatch_item_selections(
        &mut self,
        runtime: &mut zeph_scene::Runtime,
    ) -> Result<bool> {
        self.item_lists.dispatch(&mut self.menu, runtime)
    }

    pub fn set_progress_preview(&mut self, draft: Option<(WidgetId, &zeph_ui::ProgressBar)>) {
        if self.progress.set_draft(draft) {
            self.cached = None;
        }
    }

    pub fn set_preview_text(&mut self, text: Option<(WidgetId, &str)>) {
        let current = self
            .preview_text
            .as_ref()
            .map(|(id, text)| (*id, text.as_str()));
        if current == text {
            return;
        }
        self.preview_text = text
            .filter(|(id, text)| {
                self.menu
                    .ui()
                    .document()
                    .nodes
                    .iter()
                    .any(|node| node.id == *id && node.validate_caption(text).is_ok())
            })
            .map(|(id, text)| (id, text.to_owned()));
        self.cached = None;
    }

    pub(crate) fn bind_gameplay_actions(
        &mut self,
        actions: &BTreeMap<String, GameplayUiAction>,
    ) -> Result<()> {
        let ids = actions
            .keys()
            .cloned()
            .map(AssetId::parse)
            .collect::<Result<Vec<_>, _>>()?;
        self.menu.allow_host_actions(ids);
        self.gameplay_actions.clone_from(actions);
        Ok(())
    }

    pub fn image_textures(&self) -> impl Iterator<Item = &AssetId> {
        self.images.textures()
    }

    pub fn image_draws(&self) -> Option<images::Draws<'_>> {
        self.images.draws(self.menu.ui().document())
    }

    pub fn has_text_effects(&self) -> bool {
        self.text_effects
    }

    pub fn bind_combat_actions(&mut self, labels: TrialHud, map: &ActionMap) -> Result<()> {
        let restart = action_hint(map, Action::Reset, "RESTART");
        if self.combat_restart != restart {
            self.combat_restart = restart;
            self.trial_status = None;
            self.lane_status = None;
        }
        if let Some(controls) = labels.controls {
            self.menu
                .set_label(controls, action_hint(map, Action::Ability, "USE ABILITY"))?;
        }
        Ok(())
    }

    pub fn hide_combat_labels(&mut self, labels: TrialHud) -> Result<()> {
        for id in labels.labels() {
            self.menu.set_hidden(id, true)?;
        }
        Ok(())
    }

    pub fn set_trial(&mut self, labels: TrialHud, trial: crate::TrialSummary) -> Result<()> {
        let readout = TrialReadout {
            health: trial.health,
            remaining: trial.hostile_remaining,
            won: trial.won,
            lost: trial.lost,
            ready: trial.cooldown_remaining == 0,
        };
        if self.trial_status == Some(readout) {
            return Ok(());
        }
        let default = combat_heading(&mut self.combat_heading, &self.menu, labels.heading);
        let (heading, status) = if readout.won {
            ("TRIAL COMPLETE", self.combat_restart.clone())
        } else if readout.lost {
            ("OUT OF HEALTH", self.combat_restart.clone())
        } else {
            let ready = if readout.ready { "READY" } else { "WAIT" };
            (
                default,
                format!(
                    "HP {}   TARGETS {}   {ready}",
                    readout.health, readout.remaining
                ),
            )
        };
        self.menu.set_label(labels.heading, heading.to_owned())?;
        self.menu.set_label(labels.status, status)?;
        self.trial_status = Some(readout);
        Ok(())
    }

    pub fn set_lane(&mut self, labels: TrialHud, lane: crate::LaneSummary) -> Result<()> {
        let readout = LaneReadout {
            phase: lane.phase,
            health: lane.hero_health,
            energy: lane.energy,
            objective: lane.objective_health,
            ready: lane.ability_ready,
        };
        if self.lane_status == Some(readout) {
            return Ok(());
        }
        let default = combat_heading(&mut self.combat_heading, &self.menu, labels.heading);
        let (heading, status) = match readout.phase {
            crate::LanePhase::Running => {
                let ready = if readout.ready { "READY" } else { "WAIT" };
                (
                    default,
                    format!(
                        "HP {}   ENERGY {}   CORE {}   {ready}",
                        readout.health, readout.energy, readout.objective
                    ),
                )
            }
            crate::LanePhase::Won => ("OBJECTIVE DOWN", self.combat_restart.clone()),
            crate::LanePhase::Lost => ("HERO DOWN", self.combat_restart.clone()),
        };
        self.menu.set_label(labels.heading, heading.to_owned())?;
        self.menu.set_label(labels.status, status)?;
        self.lane_status = Some(readout);
        Ok(())
    }

    pub fn set_duel(
        &mut self,
        labels: TrialHud,
        summary: crate::presenter::DuelReadout,
    ) -> Result<()> {
        use zeph_gameplay::duel::DuelOutcome;

        if self.duel_status == Some(summary) {
            return Ok(());
        }
        let default = combat_heading(&mut self.combat_heading, &self.menu, labels.heading);
        let heading = match summary.outcome {
            DuelOutcome::Running => default,
            DuelOutcome::PlayerOne => "P1 WINS",
            DuelOutcome::PlayerTwo => "P2 WINS",
            DuelOutcome::Draw => "DRAW",
        };
        let [one, two] = summary.health;
        let status = if summary.outcome == DuelOutcome::Running {
            let hitstop = if summary.frozen { "   HITSTOP" } else { "" };
            format!("P1 {one}   P2 {two}   TIME {}{hitstop}", summary.seconds)
        } else {
            format!("P1 {one}   P2 {two}   R RESTART")
        };
        self.menu.set_label(labels.heading, heading.to_owned())?;
        self.menu.set_label(labels.status, status)?;
        self.duel_status = Some(summary);
        Ok(())
    }

    pub fn append(&mut self, extent: Extent, world: &mut Vec<Vertex>) -> Result<usize> {
        let world_end = world.len();
        let glyph_start = self.append_overlay(extent, world)?;
        if extent.has_area() {
            // Reserve the highest reverse-Z depths for UI painter order.
            for vertex in &mut world[..world_end] {
                vertex.clip_position[2] *= 0.98;
            }
        }
        Ok(glyph_start)
    }

    pub fn append_overlay(&mut self, extent: Extent, vertices: &mut Vec<Vertex>) -> Result<usize> {
        if !extent.has_area() {
            return Ok(vertices.len());
        }
        let size = [extent.width as f32, extent.height as f32];
        self.menu.layout(size, [0.0; 4])?;
        let world_vertices = vertices.len();
        let key = (
            extent,
            self.menu.ui().paint_revision(),
            self.preview_text.as_ref().map_or(0, |_| world_vertices),
        );
        if self.cached != Some(key) {
            self.cached = None;
            if let Some((id, text)) = self.preview_text.take() {
                let draft = self.compose_overlay(size, Some((id, &text)));
                self.preview_text = Some((id, text));
                if draft.is_err() || !self.overlay_fits(world_vertices) {
                    self.compose_overlay(size, None)?;
                }
            } else {
                self.compose_overlay(size, None)?;
            }
            self.cached = Some(key);
        }
        ensure!(
            self.overlay_fits(world_vertices),
            "runtime UI and scene exceed the vertex submission limit"
        );
        vertices.extend_from_slice(&self.opaque);
        let textured_start = vertices.len();
        vertices.extend_from_slice(&self.glyphs);
        vertices.extend_from_slice(self.images.vertices());
        Ok(textured_start)
    }

    fn compose_overlay(&mut self, size: [f32; 2], text: Option<(WidgetId, &str)>) -> Result<()> {
        self.opaque.clear();
        self.glyphs.clear();
        self.images.clear();
        paint::append(
            self.menu.ui(),
            size,
            &mut self.opaque,
            &mut self.glyphs,
            &mut self.images,
            &mut self.labels,
            paint::Overrides {
                text,
                progress: &self.progress,
            },
        )
    }

    fn overlay_fits(&self, world_vertices: usize) -> bool {
        world_vertices + self.opaque.len() + self.glyphs.len() + self.images.vertices().len()
            <= MAX_VERTICES
    }
}

fn combat_heading<'a>(cache: &'a mut Option<String>, menu: &Menu, heading: WidgetId) -> &'a str {
    cache.get_or_insert_with(|| {
        menu.ui()
            .document()
            .nodes
            .iter()
            .find(|node| node.id == heading)
            .map_or_else(String::new, |node| node.text.clone())
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_settings_preset_label_is_optional_and_validated() -> Result<()> {
        let document = Document::from_json(include_bytes!(
            "../../../projects/showcase/assets/ui/player-settings.json"
        ))?;
        let legacy: PlayerSettingsLabels =
            serde_json::from_str(r#"{"detail":31,"status":32,"confirmation":43}"#)?;
        assert!(legacy.preset.is_none());
        legacy.validate(&document)?;

        let mut labels = PlayerSettingsLabels {
            preset: Some(37),
            ..legacy
        };
        labels.validate(&document)?;
        labels.preset = Some(labels.status);
        assert!(labels.validate(&document).is_err());
        labels.preset = Some(35);
        assert!(labels.validate(&document).is_err());
        Ok(())
    }

    #[test]
    fn trial_hud_uses_rebound_controls_and_reserves_generated_text() -> Result<()> {
        let document = Document::from_json(include_bytes!(
            "../../../projects/showcase/assets/ui/ability-trials.json"
        ))?;
        let labels = TrialHud {
            heading: 3,
            status: 4,
            controls: Some(6),
        };
        labels.validate(&document, "trial")?;
        let mut map = ActionMap::default();
        for binding in &mut map.bindings {
            if binding.context == InputContext::Gameplay {
                match (binding.control, binding.action) {
                    (Control::Keyboard(Key::F), Action::Ability) => {
                        binding.control = Control::Keyboard(Key::Q);
                    }
                    (Control::Keyboard(Key::R), Action::Reset) => {
                        binding.control = Control::Keyboard(Key::T);
                    }
                    _ => {}
                }
            }
        }
        map.validate()?;
        let world_limit = (0..=MAX_VERTICES)
            .rev()
            .find(|&world| validate_world_budget(&document, world, None, None).is_ok())
            .expect("valid authored display");
        assert!(validate_world_budget(&document, world_limit, Some(labels), None).is_err());
        let mut ui = RuntimeUi::new(document, &std::collections::HashMap::new(), false)?;
        ui.bind_combat_actions(labels, &map)?;
        let won = crate::TrialSummary {
            health: 80,
            hostile_remaining: 0,
            won: true,
            lost: false,
            cooldown_remaining: 6,
        };
        ui.set_trial(labels, won)?;
        let node = |ui: &RuntimeUi, id| {
            ui.menu
                .ui()
                .document()
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap()
                .text
                .clone()
        };
        assert_eq!(node(&ui, 3), "TRIAL COMPLETE");
        assert_eq!(node(&ui, 4), "T / X RESTART");
        assert_eq!(node(&ui, 6), "Q / LB USE ABILITY");
        map.bindings
            .iter_mut()
            .find(|binding| binding.control == Control::Keyboard(Key::T))
            .unwrap()
            .control = Control::Mouse(zeph_input::MouseControl::WheelUp);
        ui.bind_combat_actions(labels, &map)?;
        ui.set_trial(labels, won)?;
        assert_eq!(node(&ui, 4), "WHEEL UP / X RESTART");
        ui.hide_combat_labels(labels)?;
        assert!(
            ui.menu
                .ui()
                .document()
                .nodes
                .iter()
                .filter(|node| labels.labels().any(|id| id == node.id))
                .all(|node| node.hidden)
        );
        Ok(())
    }
}
#[test]
fn preview_caption_renders_with_selected_font_and_recovers_at_the_vertex_limit() -> Result<()> {
    let document = Document::from_json(
        br#"{
          "schema_version": 2,
          "nodes": [{"id":1,"layer":"hud","kind":{"type":"label"},"font":"proportional",
                     "text":"Short","layout":{"size":[300,40]}}]
        }"#,
    )?;
    let mut ui = RuntimeUi::new(document, &HashMap::new(), true)?;
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let mut authored = Vec::new();
    ui.append_overlay(extent, &mut authored)?;
    assert!(authored.iter().any(|vertex| is_shaped_glyph(vertex.uv[1])));
    ui.set_preview_text(Some((1, "Café with longer text")));
    let mut draft = Vec::new();
    ui.append_overlay(extent, &mut draft)?;
    assert!(draft.len() > authored.len());
    assert_eq!(ui.menu.ui().document().nodes[0].text, "Short");
    let mut full = vec![Vertex::default(); MAX_VERTICES - authored.len()];
    ui.append_overlay(extent, &mut full)?;
    assert_eq!(full.len(), MAX_VERTICES);
    ui.set_preview_text(None);
    draft.clear();
    ui.append_overlay(extent, &mut draft)?;
    assert_eq!(draft.len(), authored.len());
    Ok(())
}
