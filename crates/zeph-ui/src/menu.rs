use std::{
    collections::HashSet,
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_input::{Action, Context, Event, InputFrame, PlayerActions, Router};

use crate::{
    Direction, Document, Intent, Layer, PreviewScrollState, Setting, TextEdit, TextMotion,
    ToggleSetting, Ui, Widget, WidgetId, text_entry::validate_entry,
};

mod preview_scroll;
#[cfg(test)]
mod tests;
mod touch;

pub use touch::TouchScope;

const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 4096;
const SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.75..=1.5;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    version: u32,
    pub ui_scale: f32,
    #[serde(
        default = "control_hints_default",
        skip_serializing_if = "control_hints_enabled"
    )]
    pub control_hints: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile_name: String,
}

fn control_hints_default() -> bool {
    true
}

fn control_hints_enabled(value: &bool) -> bool {
    *value
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            ui_scale: 1.0,
            control_hints: control_hints_default(),
            profile_name: String::new(),
        }
    }
}

impl Settings {
    fn validate(self) -> Result<Self> {
        ensure!(
            self.version == VERSION,
            "unknown runtime UI settings version"
        );
        ensure!(
            SCALE_RANGE.contains(&self.ui_scale),
            "UI scale is outside 0.75 to 1.5"
        );
        validate_entry(&self.profile_name)?;
        Ok(self)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "settings exceed 4 KiB"
        );
        serde_json::from_slice::<Self>(&bytes)?.validate()
    }

    fn save(&self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(temporary.as_file_mut(), self)?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(path)
            .with_context(|| format!("replace {}", path.display()))?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    pub layer: Layer,
    pub focus: Option<WidgetId>,
    pub saved: Settings,
    pub effective: Settings,
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
    Hover,
}

pub fn touch_pointer_id(device: impl Hash, contact: u64) -> u64 {
    let mut hash = DefaultHasher::new();
    (device, contact).hash(&mut hash);
    hash.finish() | 1
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Pause,
    Back,
    Navigate {
        direction: Direction,
    },
    Activate,
    SetScale {
        value: f32,
    },
    SetToggle {
        setting: ToggleSetting,
        checked: bool,
    },
    Text {
        edit: TextEdit,
    },
    Scroll {
        position: [f32; 2],
        rows: f32,
    },
    Pointer {
        id: u64,
        phase: PointerPhase,
        position: [f32; 2],
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "Recorded action frames keep the public payload inline"
)]
pub enum RecordedInput {
    Actions { frame: InputFrame },
    Command { command: Command },
    ClearPointers,
}

pub struct Menu {
    ui: Ui,
    saved: Settings,
    preview: Option<Settings>,
    path: Option<PathBuf>,
    pixel_scale: f32,
    authoring_preview: Option<(Layer, [f32; 4])>,
    preview_expanded_sections: bool,
    preview_scroll: Option<PreviewScrollState>,
    runtime_scroll: Option<PreviewScrollState>,
    test_insets: Option<[f32; 4]>,
    settings_return: Option<Layer>,
    confirm_return: Layer,
    page_history: Vec<Layer>,
    recorded_input: Option<Vec<RecordedInput>>,
    host_actions: Vec<(Layer, AssetId)>,
    allowed_host_actions: Option<HashSet<AssetId>>,
}

fn captures_actions(frame: &InputFrame) -> bool {
    frame.context == Context::Menu || frame.players[0].pressed(Action::Cancel)
}

impl Menu {
    pub fn validate_document(document: &Document) -> Result<()> {
        let index = crate::document::Index::build(document)?;
        Self::validate_menu(document, &index.layers)
    }

    fn validate_menu(document: &Document, widget_layers: &[Layer]) -> Result<()> {
        for layer in &document.layers {
            if let Some(policy) = layer.policy {
                ensure!(
                    policy.capture_gameplay == policy.capture_navigation,
                    "runtime menu uses one action context for gameplay and navigation"
                );
            }
        }
        let mut has_entry = false;
        for (node, layer) in document.nodes.iter().zip(widget_layers.iter().copied()) {
            if node.kind == Widget::TextEntry {
                let policy = document
                    .layers
                    .iter()
                    .find(|config| config.layer == layer)
                    .and_then(|config| config.policy)
                    .unwrap_or_else(|| layer.default_policy());
                ensure!(
                    layer == Layer::Settings && !has_entry && policy.capture_navigation,
                    "profile name is limited to one field on navigation-capturing Settings"
                );
                has_entry = true;
            }
            if let Widget::Slider {
                setting, min, max, ..
            } = node.kind
            {
                ensure!(
                    layer == Layer::Settings
                        && setting == Setting::UiScale
                        && SCALE_RANGE.contains(&min)
                        && SCALE_RANGE.contains(&max),
                    "unsupported runtime menu slider or range on widget {}",
                    node.id
                );
            }
            if matches!(node.kind, Widget::Toggle { .. }) {
                ensure!(
                    layer == Layer::Settings,
                    "runtime menu toggle {} belongs on Settings",
                    node.id
                );
            }
            if let Widget::ChoiceList { setting, .. } = node.kind {
                ensure!(
                    layer == Layer::Settings
                        && setting == Setting::UiScale
                        && node
                            .choices
                            .iter()
                            .all(|choice| SCALE_RANGE.contains(&choice.value)),
                    "unsupported runtime menu choice list or value on widget {}",
                    node.id
                );
            }
            if let Widget::Button { intent } = &node.kind {
                let expected = match intent {
                    Intent::HostAction { .. }
                    | Intent::ActionList { .. }
                    | Intent::OpenPage { .. }
                    | Intent::Back => layer,
                    Intent::Pause => Layer::Hud,
                    Intent::OpenSettings if matches!(layer, Layer::Named(_)) => layer,
                    Intent::Resume | Intent::OpenSettings => Layer::Pause,
                    Intent::AcceptSettings | Intent::CancelSettings | Intent::OpenConfirm => {
                        Layer::Settings
                    }
                    Intent::SetSetting {
                        setting: Setting::UiScale,
                        value,
                    } if SCALE_RANGE.contains(value) => Layer::Settings,
                    Intent::Confirm | Intent::CancelConfirm => Layer::Confirm,
                    Intent::SetSetting { .. } | Intent::SetToggle { .. } => {
                        anyhow::bail!("unsupported setting on widget {}", node.id)
                    }
                };
                ensure!(
                    layer == expected,
                    "runtime menu widget {} belongs on {expected:?}",
                    node.id
                );
            }
        }
        Ok(())
    }

    pub fn new(document: Document) -> Result<Self> {
        let startup_layer = document.startup_layer;
        let mut ui = Ui::new(document)?;
        Self::validate_menu(ui.document(), &ui.index.layers)?;
        ui.set_layer(startup_layer);
        let mut menu = Self {
            ui,
            saved: Settings::default(),
            preview: None,
            path: None,
            pixel_scale: 1.0,
            authoring_preview: None,
            preview_expanded_sections: true,
            preview_scroll: None,
            runtime_scroll: None,
            test_insets: None,
            settings_return: None,
            confirm_return: Layer::Settings,
            page_history: Vec::new(),
            recorded_input: None,
            host_actions: Vec::new(),
            allowed_host_actions: Some(HashSet::new()),
        };
        menu.update_widgets()?;
        Ok(menu)
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn enable_unicode_entry(&mut self) {
        self.ui.enable_unicode_entry();
    }

    pub fn set_entry_typeface(&mut self, id: AssetId, typeface: Arc<zeph_text::Typeface>) {
        self.ui.set_entry_typeface(id, typeface);
    }

    pub fn set_label(&mut self, id: WidgetId, text: String) -> Result<()> {
        self.ui.set_text(id, text)
    }

    pub fn set_hidden(&mut self, id: WidgetId, hidden: bool) -> Result<()> {
        self.ui.set_hidden(id, hidden)
    }

    pub fn set_runtime_hidden(&mut self, hidden: &[WidgetId]) {
        self.ui.set_runtime_hidden(hidden);
    }

    pub fn set_disabled(&mut self, id: WidgetId, disabled: bool) -> Result<()> {
        self.ui.set_disabled(id, disabled)
    }

    pub fn bind_script_widget_flags(&mut self, flags: &[(WidgetId, bool, bool)]) -> Result<()> {
        self.ui.bind_script_widget_flags(flags)
    }

    pub fn apply_script_widget_flags(
        &mut self,
        flags: impl IntoIterator<Item = (WidgetId, bool, bool)>,
    ) {
        self.ui.apply_script_widget_flags(flags);
    }

    pub fn set_gameplay_items(
        &mut self,
        id: WidgetId,
        items: &zeph_gameplay::GameplayItems,
        selection: Option<&str>,
    ) {
        self.ui.set_gameplay_items(id, items, selection);
    }

    pub fn set_gameplay_items_filtered(
        &mut self,
        id: WidgetId,
        items: &zeph_gameplay::GameplayItems,
        selection: Option<&str>,
        query: Option<&str>,
    ) {
        self.ui
            .set_gameplay_items_filtered(id, items, selection, query);
    }

    pub fn drain_item_selections(&mut self) -> Vec<(WidgetId, String)> {
        std::mem::take(&mut self.ui.item_selections)
    }

    pub fn enable_host_actions(&mut self) {
        self.allowed_host_actions = None;
    }

    pub fn allow_host_actions(&mut self, actions: impl IntoIterator<Item = AssetId>) {
        if let Some(allowed) = &mut self.allowed_host_actions {
            allowed.extend(actions);
        }
    }

    pub fn drain_host_actions(&mut self) -> Vec<(Layer, AssetId)> {
        std::mem::take(&mut self.host_actions)
    }

    pub fn drain_host_actions_matching(
        &mut self,
        mut matches: impl FnMut(&AssetId) -> bool,
    ) -> impl Iterator<Item = (Layer, AssetId)> {
        self.host_actions.extract_if(.., move |(_, id)| matches(id))
    }

    pub fn request_confirmation(&mut self) -> Result<()> {
        self.dispatch(Intent::OpenConfirm)
    }

    pub fn close_confirmation(&mut self) -> Result<()> {
        self.dispatch(Intent::CancelConfirm)
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            layer: self.ui.layer(),
            focus: self.ui.focus(),
            saved: self.saved.clone(),
            effective: self.effective().clone(),
            paused: self.is_paused(),
        }
    }

    pub fn is_previewing_settings(&self) -> bool {
        self.preview.is_some()
    }

    pub fn configure(&mut self, path: PathBuf) -> Result<()> {
        let saved = Settings::load(&path).with_context(|| format!("read {}", path.display()));
        self.path = Some(path);
        self.saved = saved?;
        self.preview = None;
        self.update_widgets()
    }

    pub fn use_replay_settings(&mut self, settings: Settings) -> Result<()> {
        self.saved = settings.validate()?;
        self.preview = None;
        self.path = None;
        self.update_widgets()
    }

    pub fn set_pixel_scale(&mut self, scale: f32) {
        if scale.is_finite() {
            self.pixel_scale = scale.clamp(0.75, 4.0);
        }
    }

    pub fn layout(&mut self, extent: [f32; 2], insets: [f32; 4]) -> Result<()> {
        let base = match self.ui.document().reference_resolution {
            Some([width, height]) => {
                let [x, y] = extent.map(|dimension| dimension.max(1.0));
                (x / width as f32).min(y / height as f32)
            }
            None => self.pixel_scale,
        };
        let scale = (self.effective().ui_scale * base).min(crate::layout::Viewport::MAX_SCALE);
        if let Some((layer, insets)) = self.authoring_preview {
            if self.preview_scroll.is_some() {
                self.keep_runtime_scroll();
            }
            self.ui.layout_preview(
                extent,
                scale,
                insets,
                layer,
                self.preview_expanded_sections,
                self.runtime_scroll.is_none(),
            )?;
            if let Some(state) = self.preview_scroll.take() {
                self.ui.restore_preview_scroll_offsets(&state);
            }
        } else {
            self.ui
                .layout(extent, scale, self.test_insets.unwrap_or(insets))?;
            if let Some(state) = self.runtime_scroll.take() {
                self.ui.restore_preview_scroll_offsets(&state);
            }
        }
        Ok(())
    }

    pub fn set_test_insets(&mut self, insets: [f32; 4]) {
        self.test_insets = Some(insets);
    }

    pub fn set_preview(&mut self, preview: Option<(Layer, [f32; 4])>) {
        if preview.is_none() && self.authoring_preview.is_some() {
            self.preview_scroll = None;
            self.page_history.clear();
            self.settings_return = None;
            self.ui.set_layer(self.ui.document().startup_layer);
        }
        self.authoring_preview = preview;
    }

    pub fn is_authoring_preview(&self) -> bool {
        self.authoring_preview.is_some()
    }

    pub fn set_preview_expanded_sections(&mut self, expanded: bool) {
        self.preview_expanded_sections = expanded;
        if self.is_authoring_preview() {
            self.ui.set_preview_expanded_sections(expanded);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.ui.layer_policy().pause_simulation
    }

    pub fn captures_gameplay(&self) -> bool {
        self.ui.layer_policy().capture_gameplay
    }

    pub fn clear_pointers(&mut self) {
        self.ui.clear_pointers();
        self.ui.finish_entry(false);
        if let Some(recorded) = &mut self.recorded_input {
            recorded.push(RecordedInput::ClearPointers);
        }
    }

    pub fn record_input(&mut self) {
        self.recorded_input = Some(Vec::new());
    }

    pub fn drain_recorded_input(&mut self) -> impl Iterator<Item = RecordedInput> + '_ {
        self.recorded_input
            .iter_mut()
            .flat_map(|events| events.drain(..))
    }

    fn input_context(&self) -> Context {
        if self.captures_gameplay() {
            Context::Menu
        } else {
            Context::Gameplay
        }
    }

    pub fn sync_router(&self, router: &mut Router) -> Result<()> {
        router.event(Event::SetContext {
            context: self.input_context(),
        })
    }

    pub fn route_actions(&mut self, router: &mut Router) -> Result<bool> {
        self.sync_router(router)?;
        let frame = router.pending();
        if !captures_actions(&frame) {
            return Ok(false);
        }
        router.next_tick();
        let recording_action = self.apply_actions(&frame)?;
        self.sync_router(router)?;
        if let Some(recorded) = &mut self.recorded_input
            && recording_action
        {
            recorded.push(RecordedInput::Actions { frame });
        }
        Ok(true)
    }

    pub fn route_frame(&mut self, frame: &InputFrame) -> Result<bool> {
        ensure!(
            frame.context == self.input_context(),
            "input frame context does not match the runtime menu"
        );
        if !captures_actions(frame) {
            return Ok(false);
        }
        self.apply_actions(frame)?;
        Ok(true)
    }

    fn apply_actions(&mut self, frame: &InputFrame) -> Result<bool> {
        let actions = &frame.players[0];
        if actions.pressed(Action::Cancel) {
            self.back()?;
            return Ok(true);
        }
        if frame.context == Context::Menu
            && !self.ui.editing_text()
            && let Some(id) = self.shortcut_target(actions)
        {
            self.ui.change_focus(self.ui.layer(), id);
            self.apply_command(Command::Activate)?;
            return Ok(true);
        }
        let mut used = false;
        for (action, direction) in [
            (Action::MoveForward, Direction::Up),
            (Action::MoveBack, Direction::Down),
            (Action::MoveLeft, Direction::Left),
            (Action::MoveRight, Direction::Right),
        ] {
            if actions.pressed(action) {
                self.apply_command(Command::Navigate { direction })?;
                used = true;
                break;
            }
        }
        if actions.pressed(Action::Confirm) {
            self.apply_command(Command::Activate)?;
            used = true;
        }
        Ok(used)
    }

    fn shortcut_target(&self, actions: &PlayerActions) -> Option<WidgetId> {
        if !actions.has_named_press() {
            return None;
        }
        let layer = self.ui.layer();
        self.ui
            .items()
            .iter()
            .filter(|item| item.layer == layer && item.enabled)
            .find(|item| {
                self.ui.document().nodes[item.node_index]
                    .menu_action
                    .as_deref()
                    .is_some_and(|name| actions.pressed(Action::Named(*name)))
            })
            .map(|item| item.id)
    }

    pub fn command(&mut self, command: Command) -> Result<bool> {
        let event = self.recorded_input.is_some().then(|| command.clone());
        let handled = self.apply_command(command)?;
        if handled && let (Some(recorded), Some(command)) = (&mut self.recorded_input, event) {
            recorded.push(RecordedInput::Command { command });
        }
        Ok(handled)
    }

    pub fn drain_button_sounds(&mut self) -> impl Iterator<Item = AssetId> + '_ {
        self.ui.drain_button_sounds()
    }

    fn apply_command(&mut self, command: Command) -> Result<bool> {
        let intent = match command {
            Command::Pause => Some(Intent::Pause),
            Command::Back => {
                self.back()?;
                return Ok(true);
            }
            Command::Navigate { direction } => {
                if self.ui.composing_text() {
                    return Ok(true);
                }
                if self.ui.editing_text() {
                    match direction {
                        Direction::Left | Direction::Right => {
                            return self.ui.edit_entry(&TextEdit::Move {
                                motion: if direction == Direction::Left {
                                    TextMotion::Left
                                } else {
                                    TextMotion::Right
                                },
                                extend: false,
                            });
                        }
                        Direction::Up | Direction::Down => self.commit_entry()?,
                    }
                }
                self.ui.navigate(direction)
            }
            Command::Activate => {
                if self.ui.composing_text() {
                    return Ok(true);
                }
                if self.ui.editing_text() {
                    self.commit_entry()?;
                    return Ok(true);
                }
                if self.preview.is_some()
                    && self.ui.focus().is_some_and(|id| self.ui.begin_entry(id))
                {
                    return Ok(true);
                }
                self.ui.activate()
            }
            Command::Text { edit } => return self.text_edit(&edit),
            Command::SetScale { value } => Some(Intent::SetSetting {
                setting: Setting::UiScale,
                value,
            }),
            Command::SetToggle { setting, checked } => Some(Intent::SetToggle { setting, checked }),
            Command::Scroll { position, rows } => {
                ensure!(
                    rows.is_finite() && position.into_iter().all(f32::is_finite),
                    "invalid UI scroll input"
                );
                let used = self.ui.scroll_at(position, rows);
                return Ok(used || self.ui.layer_policy().capture_pointer);
            }
            Command::Pointer {
                id,
                phase,
                position,
            } => {
                ensure!(
                    position.iter().all(|coordinate| coordinate.is_finite()),
                    "invalid pointer position"
                );
                let captured = self.ui.layer_policy().capture_pointer
                    || self.ui.captures(id)
                    || matches!(phase, PointerPhase::Down) && self.ui.has_pointer_target(position);
                if matches!(phase, PointerPhase::Down)
                    && let Some(widget) = self.ui.entry_widget()
                    && self.ui.hit_test(position) != Some(widget)
                {
                    self.commit_entry()?;
                }
                let intent = match phase {
                    PointerPhase::Down => self.ui.pointer_down(id, position),
                    PointerPhase::Move => {
                        if id == 0 {
                            self.ui.pointer_hover(Some(position));
                        }
                        self.ui.pointer_move(id, position)
                    }
                    PointerPhase::Up => self.ui.pointer_up(id, position),
                    PointerPhase::Cancel => {
                        self.ui.pointer_cancel(id);
                        None
                    }
                    PointerPhase::Hover => {
                        self.ui.pointer_hover(Some(position));
                        None
                    }
                };
                let handled = captured || self.ui.captures(id) || intent.is_some();
                if let Some(intent) = intent {
                    if matches!(phase, PointerPhase::Up)
                        && matches!(intent, Intent::OpenPage { .. } | Intent::OpenSettings)
                        && let Some(item) = self
                            .ui
                            .hit_test(position)
                            .and_then(|id| self.ui.item(id))
                            .copied()
                    {
                        self.ui.change_focus(item.layer, item.id);
                    }
                    self.dispatch(intent)?;
                }
                return Ok(handled);
            }
        };
        if let Some(intent) = intent {
            self.dispatch(intent)?;
        }
        Ok(true)
    }

    fn text_edit(&mut self, edit: &TextEdit) -> Result<bool> {
        if !self.ui.editing_text() {
            return Ok(false);
        }
        match edit {
            TextEdit::Commit if !self.ui.composing_text() => self.commit_entry()?,
            TextEdit::Cancel => {
                if !self.ui.cancel_text_composition() {
                    self.ui.finish_entry(false);
                }
            }
            TextEdit::Next { backwards } if !self.ui.composing_text() => {
                self.commit_entry()?;
                let direction = if *backwards {
                    Direction::Up
                } else {
                    Direction::Down
                };
                if let Some(intent) = self.ui.navigate(direction) {
                    self.dispatch(intent)?;
                }
            }
            TextEdit::Next { .. } | TextEdit::Commit => {}
            _ => return self.ui.edit_entry(edit),
        }
        Ok(true)
    }

    fn commit_entry(&mut self) -> Result<()> {
        if let Some(text) = self.ui.finish_entry(true) {
            let settings = self
                .preview
                .as_mut()
                .context("settings preview was not opened")?;
            self.ui.update_entry(&text);
            settings.profile_name = text;
        }
        Ok(())
    }

    fn effective(&self) -> &Settings {
        self.preview.as_ref().unwrap_or(&self.saved)
    }

    fn update_widgets(&mut self) -> Result<()> {
        let settings = self.preview.as_ref().unwrap_or(&self.saved);
        self.ui.set_slider(Setting::UiScale, settings.ui_scale)?;
        self.ui
            .set_toggle(ToggleSetting::ControlHints, settings.control_hints);
        self.ui.update_entry(&settings.profile_name);
        Ok(())
    }

    fn return_from_settings(&mut self) {
        let page = self
            .settings_return
            .take()
            .unwrap_or(match self.ui.document().startup_layer {
                page @ Layer::Named(_) => page,
                _ => Layer::Pause,
            });
        self.ui.set_layer(page);
    }

    fn back(&mut self) -> Result<()> {
        if self.ui.editing_text() {
            if !self.ui.cancel_text_composition() {
                self.ui.finish_entry(false);
            }
            return Ok(());
        }
        let intent = match self.ui.layer() {
            Layer::Hud => Intent::Pause,
            Layer::Pause => Intent::Resume,
            Layer::Settings => Intent::CancelSettings,
            Layer::Confirm => Intent::CancelConfirm,
            Layer::Named(_) => {
                if let Some(page) = self.page_history.pop() {
                    self.ui.set_layer(page);
                }
                return Ok(());
            }
        };
        self.dispatch(intent)
    }

    fn dispatch(&mut self, intent: Intent) -> Result<()> {
        let layer = self.ui.layer();
        match intent {
            Intent::HostAction { id } => self.queue_host_actions(layer, [id])?,
            Intent::ActionList { actions } => self.queue_host_actions(layer, actions)?,
            Intent::OpenPage { page } => {
                if page != layer {
                    if let Some(index) = self
                        .page_history
                        .iter()
                        .position(|previous| *previous == page)
                    {
                        self.page_history.truncate(index);
                    } else {
                        self.page_history.push(layer);
                    }
                    self.ui.set_layer(page);
                }
            }
            Intent::Back => self.back()?,
            Intent::Pause if layer == Layer::Hud => self.ui.set_layer(Layer::Pause),
            Intent::Resume if layer == Layer::Pause => {
                if self.ui.document().startup_layer == Layer::Hud {
                    self.ui.set_layer(Layer::Hud);
                }
            }
            Intent::OpenSettings if matches!(layer, Layer::Pause | Layer::Named(_)) => {
                if let Some(index) = self
                    .page_history
                    .iter()
                    .position(|previous| matches!(previous, Layer::Settings | Layer::Confirm))
                {
                    self.page_history.truncate(index);
                } else {
                    self.preview = Some(self.saved.clone());
                    self.settings_return = Some(layer);
                }
                self.ui.set_layer(Layer::Settings);
            }
            Intent::SetSetting {
                setting: Setting::UiScale,
                value,
            } if layer == Layer::Settings => {
                ensure!(
                    SCALE_RANGE.contains(&value),
                    "UI scale is outside 0.75 to 1.5"
                );
                self.preview
                    .as_mut()
                    .context("settings preview was not opened")?
                    .ui_scale = value;
                self.update_widgets()?;
            }
            Intent::SetToggle {
                setting: ToggleSetting::ControlHints,
                checked,
            } if layer == Layer::Settings => {
                self.preview
                    .as_mut()
                    .context("settings preview was not opened")?
                    .control_hints = checked;
                self.ui.set_toggle(ToggleSetting::ControlHints, checked);
            }
            Intent::AcceptSettings if layer == Layer::Settings => {
                let candidate = self
                    .preview
                    .as_ref()
                    .context("settings preview was not opened")?;
                if let Some(path) = self.path.as_deref() {
                    Settings::load(path).context("Existing UI settings could not be read")?;
                    candidate.save(path)?;
                }
                self.saved = self.preview.take().expect("preview was checked");
                self.return_from_settings();
            }
            Intent::CancelSettings if layer == Layer::Settings => {
                self.preview = None;
                self.update_widgets()?;
                self.return_from_settings();
            }
            Intent::OpenConfirm if layer == Layer::Settings => {
                self.confirm_return = layer;
                self.ui.set_layer(Layer::Confirm);
            }
            Intent::Confirm if layer == Layer::Confirm => {
                self.preview
                    .as_mut()
                    .context("settings preview was not opened")?
                    .ui_scale = Settings::default().ui_scale;
                self.update_widgets()?;
                self.ui.set_layer(self.confirm_return);
            }
            Intent::CancelConfirm if layer == Layer::Confirm => {
                self.ui.set_layer(self.confirm_return)
            }
            _ => anyhow::bail!("runtime UI intent {intent:?} is unavailable on {layer:?}"),
        }
        Ok(())
    }

    fn queue_host_actions(
        &mut self,
        layer: Layer,
        actions: impl AsRef<[AssetId]> + IntoIterator<Item = AssetId>,
    ) -> Result<()> {
        if self
            .allowed_host_actions
            .as_ref()
            .is_some_and(|allowed| !actions.as_ref().iter().all(|id| allowed.contains(id)))
        {
            return Ok(());
        }
        ensure!(
            self.host_actions.len() + actions.as_ref().len() <= 16,
            "too many queued runtime UI actions"
        );
        self.host_actions
            .extend(actions.into_iter().map(|id| (layer, id)));
        Ok(())
    }
}
