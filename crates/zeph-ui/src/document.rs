use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_NODES: usize = 512;
pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_TEXT_BYTES: usize = 256;
pub const MAX_CHOICES: usize = 128;
pub const MAX_VISIBLE_CHOICES: u8 = 12;
const MAX_LOGICAL_SIZE: f32 = 16_384.0;

pub type WidgetId = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    #[default]
    Hud,
    Pause,
    Settings,
    Confirm,
}

impl Layer {
    pub(crate) fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn default_policy(self) -> LayerPolicy {
        let modal = self != Self::Hud;
        LayerPolicy {
            capture_pointer: modal,
            capture_navigation: modal,
            capture_gameplay: modal,
            pause_simulation: modal,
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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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
    HostAction {
        id: u16,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Widget {
    #[default]
    Panel,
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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    #[default]
    Contain,
    Cover,
    Stretch,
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
    pub fn interactive(self) -> bool {
        matches!(
            self,
            Self::Button { .. }
                | Self::Slider { .. }
                | Self::Toggle { .. }
                | Self::ChoiceList { .. }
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
    pub anchor: [Anchor; 2],
    pub size: Option<[f32; 2]>,
    pub min_size: [f32; 2],
    pub max_size: Option<[f32; 2]>,
    pub padding: [f32; 4],
    pub gap: f32,
    pub clip: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub scroll_y: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            flow: Flow::Overlay,
            columns: 2,
            anchor: [Anchor::Start; 2],
            size: None,
            min_size: [0.0; 2],
            max_size: None,
            padding: [0.0; 4],
            gap: 0.0,
            clip: false,
            scroll_y: false,
        }
    }
}

impl Layout {
    fn validate(self) -> Result<()> {
        ensure!(
            self.columns > 0 && self.columns <= 32,
            "invalid grid column count"
        );
        let dimensions = self
            .min_size
            .into_iter()
            .chain(self.max_size.into_iter().flatten())
            .chain(self.size.into_iter().flatten())
            .chain(self.padding)
            .chain([self.gap]);
        ensure!(
            dimensions
                .into_iter()
                .all(|value| (0.0..=MAX_LOGICAL_SIZE).contains(&value)),
            "invalid layout dimension"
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
}

impl Node {
    pub fn same_authored_values(&self, other: &Self) -> bool {
        self == other
            && layout_numbers(self.layout)
                .map(f32::to_bits)
                .eq(layout_numbers(other.layout).map(f32::to_bits))
            && slider_bits(self.kind) == slider_bits(other.kind)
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
}

fn slider_bits(widget: Widget) -> Option<[u32; 4]> {
    match widget {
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
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub layers: Vec<LayerConfig>,
}

impl Document {
    pub fn image_textures(&self) -> impl Iterator<Item = &AssetId> {
        self.nodes
            .iter()
            .filter_map(|node| node.image.as_ref().map(|image| &image.texture))
    }
    pub fn same_authored_values(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.nodes.len() == other.nodes.len()
            && self
                .nodes
                .iter()
                .zip(&other.nodes)
                .all(|(a, b)| a.same_authored_values(b))
            && [Layer::Hud, Layer::Pause, Layer::Settings, Layer::Confirm]
                .into_iter()
                .all(|layer| self.layer_config(layer) == other.layer_config(layer))
    }

    fn layer_config(&self, layer: Layer) -> Option<LayerConfig> {
        self.layers
            .iter()
            .copied()
            .find(|config| config.layer == layer)
            .filter(|config| config.focus.is_some() || config.policy.is_some())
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
    pub roots: [Vec<usize>; 4],
    pub layers: Vec<Layer>,
    pub configs: [Option<LayerConfig>; 4],
    scroll_parents: Vec<Option<usize>>,
}

impl Index {
    pub fn scroll_parent(&self, index: usize) -> Option<usize> {
        self.scroll_parents.get(index).copied().flatten()
    }

    pub fn build(document: &Document) -> Result<Self> {
        ensure!(
            document.schema_version == SCHEMA_VERSION,
            "unsupported UI schema version {}",
            document.schema_version
        );
        ensure!(
            document.nodes.len() <= MAX_NODES,
            "UI document has too many widgets"
        );
        ensure!(
            document.layers.len() <= 4,
            "UI document has too many layer definitions"
        );
        let mut ids = BTreeMap::new();
        for (index, node) in document.nodes.iter().enumerate() {
            ensure!(
                node.id > 0 && ids.insert(node.id, index).is_none(),
                "invalid or duplicate UI widget ID {}",
                node.id
            );
            validate_node(node).with_context(|| format!("UI widget {}", node.id))?;
        }
        let mut index = Self {
            ids,
            children: vec![Vec::new(); document.nodes.len()],
            roots: std::array::from_fn(|_| Vec::new()),
            layers: Vec::with_capacity(document.nodes.len()),
            configs: [None; 4],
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
                    cursor.kind == Widget::Panel,
                    "UI parent {parent} must be a panel"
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
                node.layer.is_none_or(|value| value == layer),
                "UI widget {} crosses a layer boundary",
                node.id
            );
            index.layers.push(layer);
            if let Some(parent) = node.parent {
                index.children[index.ids[&parent]].push(node_index);
            } else {
                index.roots[layer.index()].push(node_index);
            }
        }
        for (node_index, node) in document.nodes.iter().enumerate() {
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
            let slot = &mut index.configs[config.layer.index()];
            ensure!(slot.is_none(), "duplicate UI layer {:?}", config.layer);
            *slot = Some(*config);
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
    if matches!(node.kind, Widget::ShapedLabel { .. }) {
        ensure!(
            node.text.len() <= MAX_TEXT_BYTES
                && node.text.chars().all(|ch| ch == '\n' || !ch.is_control()),
            "shaped UI text must be at most {MAX_TEXT_BYTES} bytes and contain no control characters except newlines"
        );
    } else {
        validate_text(&node.text)?;
    }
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
        !node.layout.scroll_y || (node.kind == Widget::Panel && node.layout.flow == Flow::Column),
        "vertical scrolling requires a column panel"
    );
    match (node.kind, &node.image) {
        (Widget::Image, Some(image)) => {
            ensure!(
                image.texture.as_str().starts_with("texture/"),
                "UI image requires a cooked texture ID"
            );
            ensure!(node.text.is_empty(), "use a label for image text");
        }
        (Widget::Image, None) => anyhow::bail!("image widget has no texture"),
        (_, Some(_)) => anyhow::bail!("image metadata requires an image widget"),
        (_, None) => {}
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
