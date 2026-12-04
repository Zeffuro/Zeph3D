use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_input::ActionName;

use crate::{ButtonAppearance, ButtonFills, TextEffects, TextFormat, TextStyle};

pub const SCHEMA_VERSION: u32 = 3;
pub const MAX_PAGES: usize = 32;
pub const MAX_NODES: usize = 512;
pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_TEXT_BYTES: usize = 256;
pub const MAX_CHOICES: usize = 128;
pub const MAX_VISIBLE_CHOICES: u8 = 12;
const MAX_LOGICAL_SIZE: f32 = 16_384.0;

pub type WidgetId = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    #[default]
    Hud,
    Pause,
    Settings,
    Confirm,
    Named(PageId),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PageId {
    bytes: [u8; 32],
    len: u8,
}

impl PageId {
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).expect("validated page ID")
    }
}

impl std::fmt::Debug for PageId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_str().fmt(formatter)
    }
}

impl Layer {
    pub const BUILTIN: [Self; 4] = [Self::Hud, Self::Pause, Self::Settings, Self::Confirm];

    pub fn named(name: &str) -> Result<Self> {
        ensure!(
            (1..=32).contains(&name.len())
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
                }),
            "UI page IDs require 1 to 32 lowercase letters, digits, hyphens or underscores"
        );
        ensure!(
            !Self::BUILTIN.iter().any(|layer| layer.as_str() == name),
            "UI page ID {name} is reserved"
        );
        let mut bytes = [0; 32];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Ok(Self::Named(PageId {
            bytes,
            len: name.len() as u8,
        }))
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Hud => "hud",
            Self::Pause => "pause",
            Self::Settings => "settings",
            Self::Confirm => "confirm",
            Self::Named(id) => id.as_str(),
        }
    }

    pub fn default_policy(self) -> LayerPolicy {
        let modal = self != Self::Hud;
        LayerPolicy {
            capture_pointer: modal,
            capture_navigation: modal,
            capture_gameplay: modal,
            pause_simulation: modal,
        }
    }
}

impl Serialize for Layer {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Layer {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        match Self::BUILTIN
            .into_iter()
            .find(|layer| layer.as_str() == name)
        {
            Some(layer) => Ok(layer),
            None => Self::named(&name).map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayerPolicy {
    pub capture_pointer: bool,
    pub capture_navigation: bool,
    pub capture_gameplay: bool,
    pub pause_simulation: bool,
}

impl LayerPolicy {
    pub(crate) fn include(&mut self, policy: Self) {
        self.capture_pointer |= policy.capture_pointer;
        self.capture_navigation |= policy.capture_navigation;
        self.capture_gameplay |= policy.capture_gameplay;
        self.pause_simulation |= policy.pause_simulation;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerConfig {
    pub layer: Layer,
    #[serde(default)]
    pub focus: Option<WidgetId>,
    #[serde(default)]
    pub policy: Option<LayerPolicy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Navigation {
    pub up: Option<WidgetId>,
    pub down: Option<WidgetId>,
    pub left: Option<WidgetId>,
    pub right: Option<WidgetId>,
}

impl Navigation {
    pub(crate) fn target(self, direction: Direction) -> Option<WidgetId> {
        match direction {
            Direction::Up => self.up,
            Direction::Down => self.down,
            Direction::Left => self.left,
            Direction::Right => self.right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    UiScale,
    MasterVolume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToggleSetting {
    ControlHints,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Intent {
    Pause,
    Resume,
    OpenSettings,
    AcceptSettings,
    CancelSettings,
    OpenConfirm,
    Confirm,
    CancelConfirm,
    OpenPage {
        page: Layer,
    },
    Back,
    HostAction {
        id: AssetId,
    },
    ActionList {
        actions: Vec<AssetId>,
    },
    SetSetting {
        setting: Setting,
        value: f32,
    },
    SetToggle {
        setting: ToggleSetting,
        checked: bool,
    },
}

pub const MAX_BUTTON_ACTIONS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFace {
    #[default]
    Default,
    Pixel,
    Proportional,
}

impl TextFace {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::Default
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Widget {
    #[default]
    Panel,
    Section {
        #[serde(default)]
        initially_open: bool,
    },
    Label,
    ShapedLabel {
        #[serde(default)]
        wrap: bool,
    },
    Image,
    TextEntry,
    Button {
        intent: Intent,
    },
    Slider {
        setting: Setting,
        min: f32,
        max: f32,
        step: f32,
        value: f32,
    },
    Toggle {
        setting: ToggleSetting,
    },
    ChoiceList {
        setting: Setting,
        rows: u8,
    },
    ItemList {
        rows: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variable: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        show_icons: bool,
    },
    ProgressBar {
        #[serde(default)]
        bar: Box<crate::ProgressBar>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    #[default]
    Contain,
    Cover,
    Stretch,
    NineSlice(NineSlice),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NineSlice {
    pub margins: [u16; 4],
    pub draw_center: bool,
}

impl Default for NineSlice {
    fn default() -> Self {
        Self {
            margins: [0; 4],
            draw_center: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub texture: AssetId,
    #[serde(default)]
    pub fit: ImageFit,
    #[serde(default, skip_serializing_if = "ImageAlpha::is_cutout")]
    pub alpha: ImageAlpha,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageAlpha {
    #[default]
    Cutout,
    Blend,
}

impl ImageAlpha {
    fn is_cutout(&self) -> bool {
        *self == Self::Cutout
    }
}

impl Widget {
    pub fn is_container(&self) -> bool {
        matches!(self, Self::Panel | Self::Section { .. })
    }

    pub fn interactive(&self) -> bool {
        matches!(
            self,
            Self::Button { .. }
                | Self::Slider { .. }
                | Self::Toggle { .. }
                | Self::ChoiceList { .. }
                | Self::ItemList { .. }
                | Self::Section { .. }
                | Self::TextEntry
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub label: String,
    pub value: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flow {
    #[default]
    Overlay,
    Row,
    Column,
    Grid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    Start,
    Center,
    End,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Layout {
    pub flow: Flow,
    pub columns: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_cell_width: Option<f32>,
    pub anchor: [Anchor; 2],
    #[serde(skip_serializing_if = "no_offset")]
    pub offset: [f32; 2],
    pub size: Option<[f32; 2]>,
    pub min_size: [f32; 2],
    pub max_size: Option<[f32; 2]>,
    pub padding: [f32; 4],
    pub gap: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column_gap: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_gap: Option<f32>,
    pub clip: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub scroll_y: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn no_offset(offset: &[f32; 2]) -> bool {
    offset.iter().all(|value| value.to_bits() == 0)
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            flow: Flow::Overlay,
            columns: 2,
            min_cell_width: None,
            anchor: [Anchor::Start; 2],
            offset: [0.0; 2],
            size: None,
            min_size: [0.0; 2],
            max_size: None,
            padding: [0.0; 4],
            gap: 0.0,
            column_gap: None,
            row_gap: None,
            clip: false,
            scroll_y: false,
        }
    }
}

impl Layout {
    pub const MAX_OFFSET: f32 = MAX_LOGICAL_SIZE;
    pub const MAX_GRID_COLUMNS: u8 = 32;
    pub(crate) const MAX_SIZE: f32 = MAX_LOGICAL_SIZE;

    fn validate(self) -> Result<()> {
        ensure!(
            (1..=Self::MAX_GRID_COLUMNS).contains(&self.columns),
            "invalid grid column count"
        );
        ensure!(
            self.min_cell_width
                .is_none_or(|value| (1.0..=MAX_LOGICAL_SIZE).contains(&value)),
            "invalid minimum grid cell width"
        );
        let dimensions = self
            .min_size
            .into_iter()
            .chain(self.max_size.into_iter().flatten())
            .chain(self.size.into_iter().flatten())
            .chain(self.padding)
            .chain([self.gap])
            .chain(self.column_gap)
            .chain(self.row_gap);
        ensure!(
            dimensions
                .into_iter()
                .all(|value| (0.0..=MAX_LOGICAL_SIZE).contains(&value)),
            "invalid layout dimension"
        );
        ensure!(
            self.offset
                .into_iter()
                .all(|value| (-Self::MAX_OFFSET..=Self::MAX_OFFSET).contains(&value)),
            "invalid layout offset"
        );
        if let Some(max) = self.max_size {
            ensure!(
                (0..2).all(|axis| self.min_size[axis] <= max[axis]),
                "inverted size limits"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: WidgetId,
    #[serde(default)]
    pub parent: Option<WidgetId>,
    #[serde(default)]
    pub layer: Option<Layer>,
    #[serde(default)]
    pub kind: Widget,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub style: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_style: Option<Box<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_appearance: Option<Box<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_fills: Option<Box<ButtonFills>>,
    #[serde(default, skip_serializing_if = "TextFace::is_default")]
    pub font: TextFace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typeface: Option<AssetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(default, skip_serializing_if = "TextFormat::is_default")]
    pub text_format: TextFormat,
    #[serde(default, skip_serializing_if = "TextEffects::is_empty")]
    pub text_effects: TextEffects,
    #[serde(default)]
    pub layout: Layout,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_if: Option<ToggleSetting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Box<Image>>,
    #[serde(default)]
    pub navigation: Navigation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_action: Option<Box<ActionName>>,
}

impl Node {
    pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=256.0;

    pub fn resolved_font_size(&self, shaped: bool) -> f32 {
        self.font_size.unwrap_or_else(|| {
            if self.uses_proportional_text()
                && shaped
                && matches!(self.style.as_str(), "" | "shaped")
                && !matches!(self.kind, Widget::ShapedLabel { .. })
            {
                return 14.0;
            }
            match self.style.as_str() {
                "display" => 36.0,
                "title" => 16.0,
                "hint" => 10.0,
                _ => 12.0,
            }
        })
    }

    pub fn validate_caption(&self, text: &str) -> Result<()> {
        self.validate_caption_with_font(
            text,
            self.font,
            self.kind != Widget::TextEntry && self.typeface.is_some(),
        )
    }

    pub(crate) fn validate_caption_with_font(
        &self,
        text: &str,
        face: TextFace,
        imported: bool,
    ) -> Result<()> {
        let multiline = matches!(self.kind, Widget::ShapedLabel { .. });
        if multiline || face == TextFace::Proportional || imported {
            ensure!(
                text.len() <= MAX_TEXT_BYTES
                    && text
                        .chars()
                        .all(|ch| (multiline && ch == '\n') || !ch.is_control()),
                "proportional UI text must be at most {MAX_TEXT_BYTES} bytes and contain no control characters"
            );
            Ok(())
        } else {
            validate_text(text)
        }
    }

    pub fn uses_proportional_text(&self) -> bool {
        match self.kind {
            Widget::ShapedLabel { .. } => true,
            Widget::Button { .. }
            | Widget::Section { .. }
            | Widget::ItemList { .. }
            | Widget::Label => match self.font {
                TextFace::Default => {
                    self.typeface.is_some()
                        || self.style == "shaped" && matches!(self.kind, Widget::Button { .. })
                }
                TextFace::Pixel => false,
                TextFace::Proportional => true,
            },
            _ => false,
        }
    }

    pub fn shares_container(&self, other: &Self) -> bool {
        self.parent == other.parent
            && (self.parent.is_some()
                || self.layer.unwrap_or_default() == other.layer.unwrap_or_default())
    }

    pub fn same_authored_values(&self, other: &Self) -> bool {
        self == other
            && layout_numbers(self.layout)
                .map(f32::to_bits)
                .eq(layout_numbers(other.layout).map(f32::to_bits))
            && slider_bits(&self.kind) == slider_bits(&other.kind)
            && self
                .choices
                .iter()
                .map(|choice| choice.value.to_bits())
                .eq(other.choices.iter().map(|choice| choice.value.to_bits()))
    }
}

fn layout_numbers(layout: Layout) -> impl Iterator<Item = f32> {
    layout
        .size
        .into_iter()
        .flatten()
        .chain(layout.min_size)
        .chain(layout.max_size.into_iter().flatten())
        .chain(layout.padding)
        .chain([layout.gap])
        .chain(layout.min_cell_width)
        .chain(layout.column_gap)
        .chain(layout.row_gap)
        .chain(layout.offset)
}

fn slider_bits(widget: &Widget) -> Option<[u32; 4]> {
    match *widget {
        Widget::Slider {
            min,
            max,
            step,
            value,
            ..
        } => Some([min, max, step, value].map(f32::to_bits)),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_resolution: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "is_hud")]
    pub startup_layer: Layer,
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub layers: Vec<LayerConfig>,
    #[serde(
        default,
        deserialize_with = "crate::text_style::deserialize_styles",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub text_styles: BTreeMap<String, TextStyle>,
    #[serde(
        default,
        deserialize_with = "crate::button_appearance::deserialize_appearances",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub button_appearances: BTreeMap<String, ButtonAppearance>,
}

fn is_hud(layer: &Layer) -> bool {
    *layer == Layer::Hud
}

impl Document {
    pub const MAX_REFERENCE_DIMENSION: u32 = MAX_LOGICAL_SIZE as u32;

    pub fn can_start_at(&self, layer: Layer) -> bool {
        match layer {
            Layer::Hud => true,
            Layer::Pause => self.schema_version >= 2,
            Layer::Named(_) => self.schema_version >= 3 && self.has_layer(layer),
            _ => false,
        }
    }

    pub fn progress_bars(&self) -> impl Iterator<Item = (WidgetId, &crate::ProgressBar)> {
        self.nodes.iter().filter_map(|node| match &node.kind {
            Widget::ProgressBar { bar } => Some((node.id, bar.as_ref())),
            _ => None,
        })
    }

    pub fn visit_widgets(&self, mut visit: impl FnMut(&Node, Layer)) -> Result<()> {
        let index = Index::build(self)?;
        for (node, layer) in self.nodes.iter().zip(index.layers) {
            visit(node, layer);
        }
        Ok(())
    }

    pub fn visit_host_actions(
        &self,
        mut visit: impl FnMut(WidgetId, Layer, &AssetId) -> Result<()>,
    ) -> Result<()> {
        let index = Index::build(self)?;
        for (node, layer) in self.nodes.iter().zip(index.layers) {
            if let Widget::Button { intent } = &node.kind {
                let actions = match intent {
                    Intent::HostAction { id } => std::slice::from_ref(id),
                    Intent::ActionList { actions } => actions,
                    _ => continue,
                };
                for id in actions {
                    visit(node.id, layer, id)?;
                }
            }
        }
        Ok(())
    }

    pub fn image_textures(&self) -> impl Iterator<Item = &AssetId> {
        self.nodes
            .iter()
            .filter_map(|node| node.image.as_ref().map(|image| &image.texture))
    }

    pub fn typefaces(&self) -> impl Iterator<Item = &AssetId> {
        self.nodes
            .iter()
            .filter_map(|node| node.typeface.as_ref())
            .chain(
                self.text_styles
                    .values()
                    .filter_map(|style| style.typeface.as_ref()),
            )
    }
    pub fn same_authored_values(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.reference_resolution == other.reference_resolution
            && self.startup_layer == other.startup_layer
            && self.text_styles == other.text_styles
            && self.button_appearances == other.button_appearances
            && self.nodes.len() == other.nodes.len()
            && self
                .nodes
                .iter()
                .zip(&other.nodes)
                .all(|(a, b)| a.same_authored_values(b))
            && self
                .layers
                .iter()
                .chain(&other.layers)
                .all(|config| self.layer_config(config.layer) == other.layer_config(config.layer))
    }

    pub fn named_pages(&self) -> impl Iterator<Item = Layer> + '_ {
        self.layers.iter().filter_map(|config| match config.layer {
            Layer::Named(_) => Some(config.layer),
            _ => None,
        })
    }

    pub fn has_layer(&self, layer: Layer) -> bool {
        !matches!(layer, Layer::Named(_)) || self.layer_config(layer).is_some()
    }

    pub fn layer_config(&self, layer: Layer) -> Option<LayerConfig> {
        self.layers
            .iter()
            .copied()
            .find(|config| config.layer == layer)
            .filter(|config| {
                matches!(layer, Layer::Named(_))
                    || config.focus.is_some()
                    || config.policy.is_some()
            })
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_DOCUMENT_BYTES,
            "UI document exceeds its size limit"
        );
        let document: Self = serde_json::from_slice(bytes).context("decode UI document")?;
        document.validate()?;
        Ok(document)
    }

    pub fn validate(&self) -> Result<()> {
        Index::build(self).map(|_| ())
    }
}

pub(crate) fn validate_text(text: &str) -> Result<()> {
    ensure!(
        text.len() <= MAX_TEXT_BYTES && text.bytes().all(|byte| (32..=126).contains(&byte)),
        "UI text must be printable ASCII and at most {MAX_TEXT_BYTES} bytes"
    );
    Ok(())
}

pub(crate) struct Index {
    pub ids: BTreeMap<WidgetId, usize>,
    pub children: Vec<Vec<usize>>,
    pub roots: BTreeMap<Layer, Vec<usize>>,
    pub layers: Vec<Layer>,
    pub configs: BTreeMap<Layer, LayerConfig>,
    scroll_parents: Vec<Option<usize>>,
}

impl Index {
    pub fn scroll_parent(&self, index: usize) -> Option<usize> {
        self.scroll_parents.get(index).copied().flatten()
    }

    pub fn build(document: &Document) -> Result<Self> {
        ensure!(
            (1..=SCHEMA_VERSION).contains(&document.schema_version),
            "unsupported UI schema version {}",
            document.schema_version
        );
        ensure!(
            document.reference_resolution.is_none_or(|resolution| {
                resolution
                    .into_iter()
                    .all(|dimension| (1..=Document::MAX_REFERENCE_DIMENSION).contains(&dimension))
            }),
            "UI reference resolution must be 1 to {} pixels per axis",
            Document::MAX_REFERENCE_DIMENSION
        );
        ensure!(
            document.can_start_at(document.startup_layer),
            "invalid runtime UI startup page {}",
            document.startup_layer.as_str()
        );
        ensure!(
            document.nodes.len() <= MAX_NODES,
            "UI document has too many widgets"
        );
        ensure!(
            document.layers.len() <= Layer::BUILTIN.len() + MAX_PAGES
                && document.named_pages().count() <= MAX_PAGES,
            "UI document has too many page definitions"
        );
        let mut ids = BTreeMap::new();
        document.validate_text_styles()?;
        document.validate_button_appearances()?;
        for (index, node) in document.nodes.iter().enumerate() {
            ensure!(
                document.schema_version >= 2
                    || !matches!(
                        node.kind,
                        Widget::Button {
                            intent: Intent::HostAction { .. }
                        }
                    ),
                "named actions require UI schema version 2"
            );
            ensure!(
                node.id > 0 && ids.insert(node.id, index).is_none(),
                "invalid or duplicate UI widget ID {}",
                node.id
            );
            document
                .validate_text_style_link(node)
                .and_then(|()| document.validate_button_appearance(node))
                .and_then(|()| validate_node(&document.styled_node(node)))
                .with_context(|| format!("UI widget {}", node.id))?;
        }
        let mut index = Self {
            ids,
            children: vec![Vec::new(); document.nodes.len()],
            roots: BTreeMap::new(),
            layers: Vec::with_capacity(document.nodes.len()),
            configs: BTreeMap::new(),
            scroll_parents: if document.nodes.iter().any(|node| node.layout.scroll_y) {
                vec![None; document.nodes.len()]
            } else {
                Vec::new()
            },
        };
        for (node_index, node) in document.nodes.iter().enumerate() {
            let mut cursor = node;
            let mut depth = 1;
            while let Some(parent) = cursor.parent {
                let parent_index = *index
                    .ids
                    .get(&parent)
                    .with_context(|| format!("unknown UI parent {parent}"))?;
                cursor = &document.nodes[parent_index];
                if cursor.layout.scroll_y {
                    index.scroll_parents[node_index].get_or_insert(parent_index);
                }
                ensure!(
                    cursor.kind.is_container(),
                    "UI parent {parent} must be a container"
                );
                depth += 1;
                ensure!(
                    depth <= MAX_DEPTH,
                    "UI hierarchy is cyclic or too deep at widget {}",
                    node.id
                );
            }
            let layer = cursor.layer.unwrap_or_default();
            ensure!(
                document.has_layer(layer),
                "UI widget {} references unknown page {}",
                node.id,
                layer.as_str()
            );
            ensure!(
                node.layer.is_none_or(|value| value == layer),
                "UI widget {} crosses a layer boundary",
                node.id
            );
            index.layers.push(layer);
            if let Some(parent) = node.parent {
                index.children[index.ids[&parent]].push(node_index);
            } else {
                index.roots.entry(layer).or_default().push(node_index);
            }
        }
        for (node_index, node) in document.nodes.iter().enumerate() {
            match node.kind {
                Widget::Button {
                    intent: Intent::OpenPage { page },
                } => ensure!(
                    document.schema_version >= 3
                        && matches!(page, Layer::Named(_))
                        && document.has_layer(page),
                    "UI widget {} has an invalid page target",
                    node.id
                ),
                Widget::Button {
                    intent: Intent::Back,
                } => ensure!(
                    document.schema_version >= 3,
                    "Back requires UI schema version 3"
                ),
                Widget::Button {
                    intent: Intent::ActionList { .. },
                } => ensure!(
                    document.schema_version >= 3,
                    "button action lists require UI schema version 3"
                ),
                _ => (),
            }
            for target in [
                node.navigation.up,
                node.navigation.down,
                node.navigation.left,
                node.navigation.right,
            ]
            .into_iter()
            .flatten()
            {
                ensure!(
                    target != node.id,
                    "UI widget {target} cannot navigate to itself"
                );
                index.validate_focus(document, index.layers[node_index], target)?;
            }
        }
        for config in &document.layers {
            ensure!(
                document.schema_version >= 3 || !matches!(config.layer, Layer::Named(_)),
                "named UI pages require schema version 3"
            );
            ensure!(
                index.configs.insert(config.layer, *config).is_none(),
                "duplicate UI page {:?}",
                config.layer
            );
            if let Some(id) = config.focus {
                index.validate_focus(document, config.layer, id)?;
            }
        }
        Ok(index)
    }

    fn validate_focus(&self, document: &Document, layer: Layer, id: WidgetId) -> Result<()> {
        let target = *self
            .ids
            .get(&id)
            .with_context(|| format!("unknown UI focus target {id}"))?;
        ensure!(
            self.layers[target] == layer && document.nodes[target].kind.interactive(),
            "UI focus target {id} must be an interactive widget in the same layer"
        );
        Ok(())
    }
}

fn validate_node(node: &Node) -> Result<()> {
    node.validate_caption(&node.text)?;
    ensure!(
        node.menu_action.is_none() || matches!(node.kind, Widget::Button { .. }),
        "only buttons support a menu shortcut"
    );
    ensure!(
        node.font == TextFace::Default
            || matches!(
                node.kind,
                Widget::Label
                    | Widget::Button { .. }
                    | Widget::Section { .. }
                    | Widget::ItemList { .. }
            )
            || node.font == TextFace::Proportional
                && matches!(node.kind, Widget::ShapedLabel { .. }),
        "a Unicode label requires a proportional font"
    );
    if !node.supports_text_style() {
        let mut local = node.text_style_values();
        if node.kind == Widget::TextEntry {
            local.typeface = None;
            local.font_size = None;
        }
        ensure!(
            local == TextStyle::default(),
            "this widget does not support these typography settings"
        );
    }
    TextStyle::validate_values(
        node.font,
        node.typeface.as_ref(),
        node.font_size,
        node.text_format,
        node.text_effects,
    )?;
    ensure!(
        node.style.len() <= 64
            && node
                .style
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
        "invalid UI style name"
    );
    node.layout.validate()?;
    ensure!(
        !matches!(node.kind, Widget::Section { .. }) || node.layout.flow == Flow::Column,
        "a collapsible section requires column flow"
    );
    ensure!(
        !node.layout.scroll_y || (node.kind == Widget::Panel && node.layout.flow == Flow::Column),
        "vertical scrolling requires a column panel"
    );
    match (&node.kind, &node.image) {
        (Widget::Image | Widget::Panel, Some(image)) => {
            ensure!(
                image.texture.as_str().starts_with("texture/"),
                "UI image requires a cooked texture ID"
            );
            if node.kind == Widget::Image {
                ensure!(node.text.is_empty(), "use a label for image text");
            }
        }
        (Widget::Image, None) => anyhow::bail!("image widget has no texture"),
        (_, Some(_)) => anyhow::bail!("image metadata requires an image or panel widget"),
        (_, None) => {}
    }
    if let Widget::ItemList {
        rows,
        variable,
        selection,
        filter,
        ..
    } = &node.kind
    {
        let max = crate::MAX_VISIBLE_ITEM_ROWS;
        ensure!(
            (1..=max).contains(rows),
            "item list requires 1 to {max} visible rows"
        );
        for name in variable.iter().chain(selection).chain(filter) {
            ensure!(
                zeph_gameplay::valid_gameplay_reference(name.as_bytes()),
                "invalid item list variable {name:?}"
            );
        }
    }
    if let Widget::ChoiceList { rows, .. } = node.kind {
        ensure!(
            (1..=MAX_VISIBLE_CHOICES).contains(&rows),
            "choice list requires 1 to {MAX_VISIBLE_CHOICES} visible rows"
        );
        ensure!(
            (1..=MAX_CHOICES).contains(&node.choices.len()),
            "choice list requires 1 to {MAX_CHOICES} choices"
        );
        let mut values = std::collections::BTreeSet::new();
        for choice in &node.choices {
            validate_text(&choice.label)?;
            ensure!(!choice.label.trim().is_empty(), "choice label is empty");
            let value = if choice.value == 0.0 {
                0.0
            } else {
                choice.value
            };
            ensure!(
                value.is_finite() && values.insert(value.to_bits()),
                "choice values must be finite and distinct"
            );
        }
    } else {
        ensure!(
            node.choices.is_empty(),
            "choices require a choice list widget"
        );
    }
    match node.kind {
        Widget::ProgressBar { ref bar } => bar.validate()?,
        Widget::Button {
            intent: Intent::ActionList { ref actions },
        } => ensure!(
            (1..=MAX_BUTTON_ACTIONS).contains(&actions.len()),
            "button action lists require 1–{MAX_BUTTON_ACTIONS} actions"
        ),
        Widget::Button {
            intent: Intent::SetSetting { .. } | Intent::SetToggle { .. },
        } => {
            anyhow::bail!("setting values must be bound through sliders or toggles")
        }
        Widget::Slider {
            min,
            max,
            step,
            value,
            ..
        } => {
            ensure!(
                min >= -MAX_LOGICAL_SIZE
                    && max <= MAX_LOGICAL_SIZE
                    && min < max
                    && step > 0.0
                    && step <= max - min
                    && min + step > min
                    && max - step < max
                    && (min..=max).contains(&value),
                "invalid UI slider range"
            );
        }
        _ => {}
    }
    Ok(())
}
