use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, RuntimeAssetDir, Texture, runtime_relative_path};
use zeph_input::{
    Action, ActionMap, Binding, Context as InputContext, Control, GamepadControl, Key,
};
use zeph_rhi::{Extent, MAX_VERTICES, Vertex};
use zeph_ui::{Document, Layer, MAX_DOCUMENT_BYTES, Widget, WidgetId, menu::Menu};

pub(crate) mod images;
mod labels;
mod paint;

const FONT_GRID: [u32; 2] = [16, 8];
const FONT_CELL: u32 = 8;

pub(super) fn is_shaped_glyph(v: f32) -> bool {
    // The shaped atlas stores the legacy bitmap font above the outline glyphs.
    v >= (FONT_GRID[1] * FONT_CELL) as f32 / zeph_text::ATLAS_SIZE[1] as f32
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UiRoot {
    document: AssetId,
    font: AssetId,
    #[serde(default, skip_serializing_if = "is_false")]
    shaped_font: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) player_settings: Option<PlayerSettingsLabels>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trial_hud: Option<TrialHud>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lane_hud: Option<TrialHud>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duel_hud: Option<TrialHud>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TrialHud {
    heading: WidgetId,
    status: WidgetId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    controls: Option<WidgetId>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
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
    pub fn validate(&self) -> Result<()> {
        runtime_ui_relative_path(&self.document)?;
        ensure!(
            self.font.as_str().starts_with("texture/"),
            "runtime UI font {} must start with texture/",
            self.font
        );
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
}

pub(super) fn validate_document(id: &AssetId, document: &Document) -> Result<()> {
    Menu::validate_document(document).with_context(|| format!("validate runtime menu {id}"))?;
    validate_world_budget(document, crate::input_workshop::VERTICES, None)
        .with_context(|| format!("validate runtime UI document {id}"))?;
    Ok(())
}

pub(super) fn validate_world_budget(
    document: &Document,
    world_vertices: usize,
    combat: Option<TrialHud>,
) -> Result<()> {
    paint::validate_budget(document, world_vertices, |id| {
        combat.map_or(0, |labels| labels.glyph_reserve(id))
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
    cached: Option<(Extent, u64)>,
    opaque: Vec<Vertex>,
    glyphs: Vec<Vertex>,
    labels: labels::Labels,
    images: images::Paint,
    combat_heading: Option<String>,
    combat_restart: String,
    trial_status: Option<TrialReadout>,
    lane_status: Option<LaneReadout>,
    duel_status: Option<crate::presenter::DuelReadout>,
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
    pub fn new(
        document: Document,
        textures: &std::collections::HashMap<AssetId, Texture>,
        shaped_font: bool,
    ) -> Result<Self> {
        let images = images::Paint::new(&document, textures)?;
        let mut menu = Menu::new(document)?;
        if shaped_font {
            menu.enable_unicode_entry();
        }
        Ok(Self {
            menu,
            cached: None,
            opaque: Vec::new(),
            glyphs: Vec::new(),
            labels: labels::Labels::new(shaped_font),
            images,
            combat_heading: None,
            combat_restart: String::new(),
            trial_status: None,
            lane_status: None,
            duel_status: None,
        })
    }

    pub fn image_textures(&self) -> impl Iterator<Item = &AssetId> {
        self.images.textures()
    }

    pub fn image_draws(&self) -> Option<images::Draws<'_>> {
        self.images.draws(self.menu.ui().document())
    }

    pub fn bind_combat_actions(&mut self, labels: TrialHud, map: &ActionMap) -> Result<()> {
        self.combat_restart = action_hint(map, Action::Reset, "RESTART");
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
        let ui = self.menu.ui();
        let key = (extent, ui.paint_revision());
        if self.cached != Some(key) {
            self.cached = None;
            self.opaque.clear();
            self.glyphs.clear();
            self.images.clear();
            paint::append(
                ui,
                size,
                &mut self.opaque,
                &mut self.glyphs,
                &mut self.images,
                &mut self.labels,
            )?;
            self.cached = Some(key);
        }
        ensure!(
            vertices.len() + self.opaque.len() + self.glyphs.len() + self.images.vertices().len()
                <= MAX_VERTICES,
            "runtime UI and scene exceed the vertex submission limit"
        );
        vertices.extend_from_slice(&self.opaque);
        let textured_start = vertices.len();
        vertices.extend_from_slice(&self.glyphs);
        vertices.extend_from_slice(self.images.vertices());
        Ok(textured_start)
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
fn action_hint(map: &ActionMap, action: Action, label: &str) -> String {
    let candidates = || {
        map.bindings
            .iter()
            .filter(|binding| binding.context == InputContext::Gameplay && binding.action == action)
    };
    let keyboard = candidates().find_map(|binding| {
        let Control::Keyboard(key) = binding.control else {
            return None;
        };
        Some(key_chord(*binding, key))
    });
    let controller = candidates().find_map(|binding| {
        let Control::Gamepad(button) = binding.control else {
            return None;
        };
        Some(gamepad_label(button))
    });
    match (keyboard, controller) {
        (Some(key), Some(pad)) => format!("{key} / {pad} {label}"),
        (Some(key), None) => format!("{key} {label}"),
        (None, Some(pad)) => format!("{pad} {label}"),
        (None, None) => format!("{label} UNBOUND"),
    }
}

fn key_chord(binding: Binding, key: Key) -> String {
    let mut keys = String::new();
    for (enabled, component) in [
        (binding.modifiers.control, "CTRL+"),
        (binding.modifiers.shift, "SHIFT+"),
        (binding.modifiers.alt, "ALT+"),
        (binding.modifiers.logo, "META+"),
    ] {
        if enabled {
            keys.push_str(component);
        }
    }
    let name = format!("{key:?}").to_ascii_uppercase();
    keys.push_str(name.strip_prefix("DIGIT").unwrap_or(&name));
    keys
}

fn gamepad_label(button: GamepadControl) -> &'static str {
    match button {
        GamepadControl::Left => "PAD LEFT",
        GamepadControl::Right => "PAD RIGHT",
        GamepadControl::Up => "PAD UP",
        GamepadControl::Down => "PAD DOWN",
        GamepadControl::Reset => "X",
        GamepadControl::Confirm => "A",
        GamepadControl::Cancel => "B/START",
        GamepadControl::Jump => "RB",
        GamepadControl::Interact => "Y",
        GamepadControl::Ability => "LB",
        GamepadControl::LookLeft => "RS LEFT",
        GamepadControl::LookRight => "RS RIGHT",
        GamepadControl::LookUp => "RS UP",
        GamepadControl::LookDown => "RS DOWN",
        GamepadControl::LeftTrigger => "LT",
        GamepadControl::RightTrigger => "RT",
    }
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
            .find(|&world| validate_world_budget(&document, world, None).is_ok())
            .expect("valid authored display");
        assert!(validate_world_budget(&document, world_limit, Some(labels)).is_err());
        let mut ui = RuntimeUi::new(document, &std::collections::HashMap::new(), false)?;
        ui.bind_combat_actions(labels, &map)?;
        ui.set_trial(
            labels,
            crate::TrialSummary {
                health: 80,
                hostile_remaining: 0,
                won: true,
                lost: false,
                cooldown_remaining: 6,
            },
        )?;
        let node = |id| {
            ui.menu
                .ui()
                .document()
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap()
        };
        assert_eq!(node(3).text, "TRIAL COMPLETE");
        assert_eq!(node(4).text, "T / X RESTART");
        assert_eq!(node(6).text, "Q / LB USE ABILITY");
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
