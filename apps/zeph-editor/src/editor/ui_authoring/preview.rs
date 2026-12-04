use std::collections::BTreeMap;

use anyhow::{Context, Result};
use eframe::egui;
use serde::Serialize;
use zeph_asset::AssetId;
use zeph_ui::{
    Direction, Document, FocusEdge, FocusEdgeKind, Layer, PreviewScrollState, Rect, Ui, WidgetId,
    menu::Menu,
};

pub(in crate::editor) use crate::preview::PreviewSettings;

use super::{Authoring, startup_preview};

#[derive(Serialize)]
#[serde(remote = "Rect")]
struct RectFields {
    min: [f32; 2],
    max: [f32; 2],
}

#[derive(Serialize)]
pub(in crate::editor) struct PreviewItem {
    pub id: WidgetId,
    #[serde(skip)]
    pub(super) slot: Rect,
    pub layer: Layer,
    #[serde(with = "RectFields")]
    pub bounds: Rect,
    #[serde(with = "RectFields")]
    pub clip: Rect,
    pub enabled: bool,
}

#[derive(Serialize)]
pub(in crate::editor) struct PreviewInspection {
    pub settings: PreviewSettings,
    pub(super) scale: f32,
    #[serde(with = "RectFields")]
    pub safe_area: Rect,
    pub focus: Option<WidgetId>,
    pub items: Vec<PreviewItem>,
    pub focus_edges: Vec<FocusEdge>,
    pub scroll_panels: Vec<PreviewScrollPanel>,
}

#[derive(Serialize)]
pub(in crate::editor) struct PreviewScrollPanel {
    pub id: WidgetId,
    pub offset: f32,
    pub maximum: f32,
    #[serde(with = "RectFields")]
    pub viewport: Rect,
    #[serde(with = "RectFields")]
    pub track: Rect,
    #[serde(serialize_with = "serialize_optional_rect")]
    pub thumb: Option<Rect>,
}

fn serialize_optional_rect<S: serde::Serializer>(
    value: &Option<Rect>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct SerializedRect(#[serde(with = "RectFields")] Rect);

    value.map(SerializedRect).serialize(serializer)
}

pub(super) struct DesignPreview {
    pub document: AssetId,
    pub menu: Menu,
    pub inspection: PreviewInspection,
}

impl DesignPreview {
    fn new(
        id: AssetId,
        settings: PreviewSettings,
        document: &Document,
        initial_section_states: bool,
        scroll: PreviewScrollState,
    ) -> Result<Self> {
        settings.validate()?;
        let mut menu = Menu::new(document.clone())?;
        menu.set_preview_expanded_sections(!initial_section_states);
        menu.set_preview(Some((settings.layer, settings.insets)));
        menu.set_preview_scroll(scroll);
        menu.layout(settings.dimensions(), [0.0; 4])?;
        let inspection = PreviewInspection::from_ui(settings, menu.ui());
        Ok(Self {
            document: id,
            menu,
            inspection,
        })
    }

    pub fn refresh(&mut self) {
        self.inspection = PreviewInspection::from_ui(self.inspection.settings, self.menu.ui());
    }
}

impl Authoring {
    pub(super) fn preview(
        &mut self,
        id: &AssetId,
        document: &Document,
        startup: Layer,
    ) -> Result<&PreviewInspection> {
        self.ensure_design_preview(id, document, startup)?;
        self.inspection
            .as_ref()
            .map(|preview| &preview.inspection)
            .context("Runtime UI preview is unavailable")
    }

    pub(super) fn ensure_design_preview(
        &mut self,
        id: &AssetId,
        document: &Document,
        startup: Layer,
    ) -> Result<()> {
        let settings = self.settings.unwrap_or_else(|| startup_preview(startup));
        if self
            .inspection
            .as_ref()
            .is_some_and(|cached| &cached.document == id && cached.inspection.settings == settings)
        {
            return Ok(());
        }
        let previous = self
            .scroll_offset(id, settings.layer)
            .cloned()
            .unwrap_or_default();
        let design = DesignPreview::new(
            id.clone(),
            settings,
            document,
            self.initial_section_states,
            previous.clone(),
        )?;
        let clamped = design.menu.preview_scroll_state();
        if previous != clamped {
            self.save_scroll_offset(id, settings.layer, clamped);
        }
        self.inspection = Some(Box::new(design));
        Ok(())
    }

    pub(super) fn scroll_offset(&self, id: &AssetId, layer: Layer) -> Option<&PreviewScrollState> {
        self.scroll_offsets.get(id)?.get(&layer)
    }

    pub(super) fn save_scroll_offset(
        &mut self,
        id: &AssetId,
        layer: Layer,
        offset: PreviewScrollState,
    ) {
        if !offset.is_empty() {
            self.scroll_offsets
                .entry(id.clone())
                .or_default()
                .insert(layer, offset);
        } else if let Some(pages) = self.scroll_offsets.get_mut(id) {
            pages.remove(&layer);
            if pages.is_empty() {
                self.scroll_offsets.remove(id);
            }
        }
    }
}

impl PreviewInspection {
    #[cfg(test)]
    pub fn new(
        settings: PreviewSettings,
        document: &Document,
        initial_section_states: bool,
    ) -> Result<Self> {
        Ok(DesignPreview::new(
            AssetId::parse("ui/preview")?,
            settings,
            document,
            initial_section_states,
            PreviewScrollState::default(),
        )?
        .inspection)
    }

    fn from_ui(settings: PreviewSettings, ui: &Ui) -> Self {
        let [left, top, right, bottom] = settings.insets;
        let [width, height] = settings.dimensions();
        let items: Vec<_> = ui
            .items()
            .iter()
            .map(|item| PreviewItem {
                id: item.id,
                slot: item.slot,
                layer: item.layer,
                bounds: item.rect,
                clip: item.clip,
                enabled: item.enabled,
            })
            .collect();
        let directions = [
            Direction::Up,
            Direction::Down,
            Direction::Left,
            Direction::Right,
        ];
        let focus_edges = items
            .iter()
            .flat_map(|item| {
                directions
                    .into_iter()
                    .filter_map(|direction| ui.focus_edge(item.id, direction))
            })
            .collect();
        let scroll_panels = items
            .iter()
            .filter_map(|item| {
                let panel = ui.scroll_panel(item.id)?;
                Some(PreviewScrollPanel {
                    id: item.id,
                    offset: panel.offset,
                    maximum: panel.maximum,
                    viewport: panel.viewport,
                    track: panel.track,
                    thumb: panel.thumb(ui.scale()),
                })
            })
            .collect();
        Self {
            settings,
            scale: ui.scale(),
            safe_area: Rect {
                min: [left, top],
                max: [width - right, height - bottom],
            },
            focus: ui.focus(),
            items,
            focus_edges,
            scroll_panels,
        }
    }

    pub fn widget_at(&self, point: [f32; 2]) -> Option<WidgetId> {
        self.items
            .iter()
            .rev()
            .find(|item| item.bounds.contains(point) && item.clip.contains(point))
            .map(|item| item.id)
    }
}

pub(in crate::editor) fn paint_guides(
    ui: &egui::Ui,
    rect: egui::Rect,
    inspection: &PreviewInspection,
    selected: Option<WidgetId>,
    show_focus: bool,
) {
    let painter = ui.painter().with_clip_rect(rect);
    let bounds =
        |bounds| super::canvas::canvas_rect(rect, inspection.settings.dimensions(), bounds);
    if inspection.settings.insets != [0.0; 4] {
        painter.rect_stroke(
            bounds(inspection.safe_area),
            0.0,
            (1.0, egui::Color32::from_rgb(255, 215, 136)),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(item) = selected.and_then(|id| inspection.items.iter().find(|item| item.id == id)) {
        painter.rect_stroke(
            bounds(item.bounds.intersect(item.clip)),
            0.0,
            (2.0, egui::Color32::from_rgb(115, 216, 255)),
            egui::StrokeKind::Inside,
        );
    }
    if show_focus {
        let centers: BTreeMap<_, _> = inspection
            .items
            .iter()
            .map(|item| (item.id, bounds(item.bounds.intersect(item.clip)).center()))
            .collect();
        for edge in &inspection.focus_edges {
            let (Some(&from), Some(&to)) = (centers.get(&edge.from), centers.get(&edge.to)) else {
                continue;
            };
            let distance = to - from;
            if distance.length() < 12.0 {
                continue;
            }
            let direction = distance.normalized();
            let offset = direction.rot90() * 3.0;
            let start = from + direction * 5.0 + offset;
            let end = to - direction * 5.0 + offset;
            let color = match edge.kind {
                FocusEdgeKind::Explicit => egui::Color32::from_rgb(139, 236, 165),
                FocusEdgeKind::Geometric => egui::Color32::from_rgb(205, 184, 255),
            };
            let stroke = egui::Stroke::new(1.5, color);
            painter.line_segment([start, end], stroke);
            let base = end - direction * 6.0;
            painter.line_segment([base + offset, end], stroke);
            painter.line_segment([base - offset, end], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_ui::menu::Command;

    fn document() -> Result<Document> {
        Document::from_json(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../projects/showcase/assets/ui/workshop.json"
        )))
    }

    #[test]
    fn preview_uses_runtime_layout_and_resolves_focus_with_disabled_targets() -> Result<()> {
        let mut document = document()?;
        let settings = PreviewSettings {
            width: 720,
            height: 480,
            insets: [24.0, 30.0, 16.0, 8.0],
            layer: Layer::Settings,
        };
        let slider = document
            .nodes
            .iter_mut()
            .find(|node| node.id == 23)
            .unwrap();
        slider.navigation.down = Some(25);
        let preview = PreviewInspection::new(settings, &document, false)?;
        assert_eq!(preview.focus, Some(23));
        assert_eq!(preview.safe_area.min, [24.0, 30.0]);
        assert_eq!(preview.safe_area.max, [704.0, 472.0]);
        assert_eq!(preview.widget_at([23.0, 30.0]), None);
        assert_eq!(preview.widget_at([40.0, 47.0]), Some(2));
        assert!(preview.focus_edges.contains(&FocusEdge {
            from: 23,
            direction: Direction::Down,
            to: 25,
            kind: FocusEdgeKind::Explicit,
        }));
        assert!(
            !preview.focus_edges.iter().any(|edge| edge.from == 23
                && matches!(edge.direction, Direction::Left | Direction::Right))
        );

        document
            .nodes
            .iter_mut()
            .find(|node| node.id == 25)
            .unwrap()
            .disabled = true;
        let preview = PreviewInspection::new(settings, &document, false)?;
        let edge = FocusEdge {
            from: 23,
            direction: Direction::Down,
            to: 24,
            kind: FocusEdgeKind::Geometric,
        };
        assert!(preview.focus_edges.contains(&edge));
        assert!(
            !preview
                .focus_edges
                .iter()
                .any(|edge| edge.to == 25 || edge.from == 25)
        );

        let mut menu = Menu::new(document)?;
        menu.layout(settings.dimensions(), settings.insets)?;
        menu.command(Command::Pause)?;
        menu.command(Command::Navigate {
            direction: Direction::Down,
        })?;
        menu.command(Command::Activate)?;
        assert_eq!(menu.ui().items().len(), preview.items.len());
        assert!(
            menu.ui()
                .items()
                .iter()
                .zip(&preview.items)
                .all(|(item, preview)| {
                    item.id == preview.id
                        && item.rect == preview.bounds
                        && item.clip == preview.clip
                })
        );
        assert_eq!(menu.ui().focus(), Some(edge.from));
        menu.command(Command::Navigate {
            direction: edge.direction,
        })?;
        assert_eq!(menu.ui().focus(), Some(edge.to));
        Ok(())
    }

    #[test]
    fn invalid_preview_settings_leave_no_layout_to_apply() -> Result<()> {
        let document = document()?;
        let default = PreviewSettings::default();
        for settings in [
            PreviewSettings {
                width: 0,
                ..default
            },
            PreviewSettings {
                width: 4096,
                height: 4096,
                ..default
            },
            PreviewSettings {
                insets: [960.0, 0.0, 0.0, 0.0],
                ..default
            },
            PreviewSettings {
                insets: [0.0, f32::NAN, 0.0, 0.0],
                ..default
            },
            PreviewSettings {
                insets: [0.0, -1.0, 0.0, 0.0],
                ..default
            },
        ] {
            assert!(PreviewInspection::new(settings, &document, false).is_err());
        }
        assert!(PreviewInspection::new(default, &document, false).is_ok());
        Ok(())
    }

    #[test]
    fn preview_section_defaults_hide_nested_contents_and_release_layout_space() -> Result<()> {
        let document = Document::from_json(
            br#"{
                "schema_version": 3,
                "nodes": [
                    {"id": 1, "layer": "hud", "kind": {"type": "panel"},
                     "layout": {"flow": "column", "gap": 8, "size": [400, 360]}},
                    {"id": 2, "parent": 1, "text": "Outer",
                     "kind": {"type": "section", "initially_open": true},
                     "layout": {"flow": "column", "gap": 8}},
                    {"id": 3, "parent": 2, "text": "Nested",
                     "kind": {"type": "section", "initially_open": false},
                     "layout": {"flow": "column"}},
                    {"id": 4, "parent": 3, "text": "Child", "kind": {"type": "label"}},
                    {"id": 5, "parent": 1, "text": "Following", "kind": {"type": "label"}}
                ]
            }"#,
        )?;
        let settings = PreviewSettings::default();
        let expanded = PreviewInspection::new(settings, &document, false)?;
        let authored = PreviewInspection::new(settings, &document, true)?;
        let item = |inspection: &PreviewInspection, id| {
            inspection
                .items
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.bounds)
        };
        assert!(item(&authored, 3).is_some());
        assert!(item(&authored, 4).is_none());
        let child = item(&expanded, 4).unwrap();
        let point = [(child.min[0] + child.max[0]) / 2.0, child.min[1] + 1.0];
        assert_eq!(expanded.widget_at(point), Some(4));
        assert_ne!(authored.widget_at(point), Some(4));
        assert!(item(&authored, 5).unwrap().min[1] < item(&expanded, 5).unwrap().min[1]);
        Ok(())
    }
}
