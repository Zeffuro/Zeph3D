use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use zeph_scene::Runtime;
use zeph_ui::{Document, FillDirection, ProgressBar, Rect, WidgetId};

use crate::GameplayValue;

fn number(value: &GameplayValue) -> Option<f64> {
    value.number().or_else(|| value.integer().map(f64::from))
}

pub(crate) fn validate(
    document: &Document,
    values: &BTreeMap<String, GameplayValue>,
) -> Result<()> {
    for (id, bar) in document.progress_bars() {
        if let Some(name) = &bar.variable {
            values.get(name).and_then(number).with_context(|| {
                format!("progress bar {id} needs an Integer or Number variable named {name:?}")
            })?;
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Values {
    bindings: Vec<(WidgetId, ProgressBar)>,
    fractions: HashMap<WidgetId, f32>,
    draft: Option<(WidgetId, ProgressBar)>,
}

impl Values {
    pub fn from_document(document: &Document) -> Self {
        Self {
            bindings: document
                .progress_bars()
                .filter(|(_, bar)| bar.variable.is_some())
                .map(|(id, bar)| (id, bar.clone()))
                .collect(),
            ..Self::default()
        }
    }

    pub fn sync(&mut self, runtime: Option<&Runtime>, design: bool) -> bool {
        if self.bindings.is_empty() {
            return false;
        }
        let Some(values) = runtime
            .filter(|_| !design)
            .and_then(Runtime::gameplay_values)
        else {
            let changed = !self.fractions.is_empty();
            self.fractions.clear();
            return changed;
        };
        let mut changed = false;
        for (id, bar) in &self.bindings {
            let fraction = bar.fraction(
                bar.variable
                    .as_ref()
                    .and_then(|name| values.get(name))
                    .and_then(number)
                    .unwrap_or(bar.value),
            );
            let current = self.fractions.entry(*id).or_insert_with(|| {
                changed |= fraction != bar.fraction(bar.value);
                fraction
            });
            changed |= *current != fraction;
            *current = fraction;
        }
        changed
    }

    pub fn set_draft(&mut self, draft: Option<(WidgetId, &ProgressBar)>) -> bool {
        let current = self.draft.as_ref().map(|(id, bar)| (*id, bar));
        if current == draft {
            return false;
        }
        self.draft = draft
            .filter(|(_, bar)| bar.validate().is_ok())
            .map(|(id, bar)| (id, bar.clone()));
        true
    }

    pub fn bar<'a>(&'a self, id: WidgetId, authored: &'a ProgressBar) -> &'a ProgressBar {
        self.draft
            .as_ref()
            .filter(|(widget, _)| *widget == id)
            .map_or(authored, |(_, bar)| bar)
    }

    pub fn filled(&self, id: WidgetId, bar: &ProgressBar, rect: Rect) -> Rect {
        let fraction = self
            .fractions
            .get(&id)
            .copied()
            .unwrap_or_else(|| bar.fraction(bar.value));
        let [width, height] = rect.size();
        let mut fill = rect;
        match bar.direction {
            FillDirection::LeftToRight => fill.max[0] = rect.min[0] + fraction * width,
            FillDirection::RightToLeft => fill.min[0] = rect.max[0] - fraction * width,
            FillDirection::BottomToTop => fill.min[1] = rect.max[1] - fraction * height,
            FillDirection::TopToBottom => fill.max[1] = rect.min[1] + fraction * height,
        }
        fill
    }
}

#[cfg(test)]
mod tests {
    use zeph_rhi::{Extent, Vertex};

    use super::*;
    use crate::{GameplayValueAction, runtime_ui::RuntimeUi};

    #[test]
    fn authored_progress_bar_uses_its_preview_and_tracks_game_values_during_play() -> Result<()> {
        let document = Document::from_json(
            br#"{
          "schema_version": 2,
          "nodes": [{"id":1,"layer":"hud","kind":{"type":"progress_bar","bar":{
            "value":25,"variable":"game/health","direction":"right_to_left"
          }},"layout":{"size":[200,20]}}]
        }"#,
        )?;
        assert!(validate(&document, &BTreeMap::new()).is_err());
        assert!(
            validate(
                &document,
                &BTreeMap::from([("game/health".into(), GameplayValue::Toggle(true))])
            )
            .is_err()
        );
        let mut ui = RuntimeUi::new(document, &HashMap::new(), false)?;
        let mut runtime = Runtime::default();
        runtime.set_scoped_gameplay_values(
            BTreeMap::new(),
            &BTreeMap::from([("health".into(), GameplayValue::Integer(100))]),
        )?;
        let paint = |ui: &mut RuntimeUi, runtime: &Runtime| -> Result<Vec<Vertex>> {
            ui.sync_progress_bars(Some(runtime));
            let mut vertices = Vec::new();
            ui.append_overlay(
                Extent {
                    width: 400,
                    height: 200,
                },
                &mut vertices,
            )?;
            Ok(vertices)
        };
        let minimum_fill_x = |vertices: &[Vertex]| {
            vertices[6..]
                .iter()
                .map(|vertex| vertex.clip_position[0])
                .reduce(f32::min)
        };
        ui.menu.set_preview(Some((zeph_ui::Layer::Hud, [0.0; 4])));
        assert_eq!(minimum_fill_x(&paint(&mut ui, &runtime)?), Some(-0.25));
        let draft = ProgressBar {
            value: 50.0,
            direction: FillDirection::RightToLeft,
            ..ProgressBar::default()
        };
        ui.set_progress_preview(Some((1, &draft)));
        assert_eq!(minimum_fill_x(&paint(&mut ui, &runtime)?), Some(-0.5));
        assert_eq!(
            ui.menu
                .ui()
                .document()
                .progress_bars()
                .next()
                .unwrap()
                .1
                .value,
            25.0
        );
        ui.set_progress_preview(None);
        ui.menu.set_preview(None);
        assert_eq!(minimum_fill_x(&paint(&mut ui, &runtime)?), Some(-1.0));
        runtime.apply_gameplay_action(
            "game/health",
            &GameplayValueAction::SubtractInteger { amount: 50 },
        )?;
        assert_eq!(minimum_fill_x(&paint(&mut ui, &runtime)?), Some(-0.5));
        runtime.apply_gameplay_action(
            "game/health",
            &GameplayValueAction::SubtractInteger { amount: 75 },
        )?;
        assert_eq!(paint(&mut ui, &runtime)?.len(), 6);
        Ok(())
    }
}
