use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_scene::Runtime;
use zeph_ui::{Document, Layer, MAX_NODES, Widget, WidgetId};

use crate::{EntityScene, GameplayValue, MAX_GAMEPLAY_TEXT_BYTES};

use super::{RuntimeUi, UiRoot};

const INTEGER_GLYPHS: usize = "-2147483648".len();
const NUMBER_GLYPHS: usize = "-1000000000.0000".len();
const MAX_LABEL_BYTES: usize = 256;

fn value_width(value: &GameplayValue) -> usize {
    match value {
        GameplayValue::Integer(_) => INTEGER_GLYPHS,
        GameplayValue::Number(_) => NUMBER_GLYPHS,
        GameplayValue::Toggle(_) => "OFF".len(),
        GameplayValue::Text(_) => MAX_GAMEPLAY_TEXT_BYTES,
        GameplayValue::Items(_) => 0,
    }
}

fn number_label(value: f64) -> String {
    let magnitude = value.abs();
    if value == 0.0 {
        "0".into()
    } else if (0.0001..1.0e9).contains(&magnitude) {
        format!("{value:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .into()
    } else {
        format!("{value:.4e}")
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GameplayLabel {
    pub(crate) widget: WidgetId,
    pub(crate) variable: String,
    pub(crate) prefix: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HudGameplayLabelBinding {
    pub variable: String,
    pub prefix: String,
}

impl crate::Scene {
    pub fn hud_label_has_builtin_binding(&self, widget: WidgetId) -> bool {
        self.effective_runtime_ui()
            .is_some_and(|ui| ui.has_builtin_label_binding(widget))
    }

    pub fn hud_gameplay_label(&self, widget: WidgetId) -> Option<HudGameplayLabelBinding> {
        let label = self
            .effective_runtime_ui()?
            .gameplay_labels
            .iter()
            .find(|label| label.widget == widget)?;
        Some(HudGameplayLabelBinding {
            variable: label.variable.clone(),
            prefix: label.prefix.clone(),
        })
    }
}

impl UiRoot {
    fn has_builtin_label_binding(&self, widget: WidgetId) -> bool {
        self.combat_hud()
            .is_some_and(|(labels, _)| labels.labels().any(|id| id == widget))
            || self.player_settings.is_some_and(|labels| {
                [labels.detail, labels.status, labels.confirmation].contains(&widget)
                    || labels.preset == Some(widget)
            })
    }

    pub(crate) fn set_gameplay_label(
        &mut self,
        widget: WidgetId,
        binding: Option<HudGameplayLabelBinding>,
    ) {
        let index = self
            .gameplay_labels
            .iter()
            .position(|label| label.widget == widget);
        match (index, binding) {
            (Some(index), None) => {
                self.gameplay_labels.remove(index);
            }
            (None, None) => {}
            (index, Some(binding)) => {
                let label = GameplayLabel {
                    widget,
                    variable: binding.variable,
                    prefix: binding.prefix,
                };
                if let Some(index) = index {
                    self.gameplay_labels[index] = label;
                } else {
                    self.gameplay_labels.push(label);
                }
            }
        }
    }

    pub(crate) fn validate_gameplay_variables(
        &self,
        values: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        if self.gameplay_labels.is_empty() {
            return Ok(());
        }
        ensure!(
            self.gameplay_labels.len() <= MAX_NODES,
            "too many runtime UI gameplay labels"
        );
        let mut widgets = HashSet::new();
        for label in &self.gameplay_labels {
            let id = label.widget;
            ensure!(
                id != 0 && widgets.insert(id),
                "runtime UI gameplay label widget {id} must be distinct and nonzero"
            );
            ensure!(
                !self.has_builtin_label_binding(id),
                "runtime UI gameplay label widget {id} already has a binding"
            );
            let value = values.get(&label.variable).with_context(|| {
                format!(
                    "runtime UI gameplay label widget {id} references undeclared variable {:?}",
                    label.variable
                )
            })?;
            ensure!(
                !matches!(value, GameplayValue::Items(_)),
                "runtime UI gameplay label widget {id} requires a scalar variable"
            );
            let max_prefix = MAX_LABEL_BYTES - value_width(value);
            ensure!(
                label.prefix.len() <= max_prefix
                    && label.prefix.bytes().all(|byte| (32..=126).contains(&byte)),
                "runtime UI gameplay label widget {id} prefix must be printable ASCII and at most {max_prefix} bytes"
            );
        }
        Ok(())
    }

    pub(super) fn validate_gameplay_label_widgets(&self, document: &Document) -> Result<()> {
        if self.gameplay_labels.is_empty() {
            return Ok(());
        }
        let mut hud_labels = HashSet::new();
        document.visit_widgets(|node, layer| {
            if layer == Layer::Hud && matches!(node.kind, Widget::Label) {
                hud_labels.insert(node.id);
            }
        })?;
        for label in &self.gameplay_labels {
            ensure!(
                hud_labels.contains(&label.widget),
                "runtime UI gameplay label widget {} must remain an ordinary HUD label. Remove its binding before deleting or changing it",
                label.widget
            );
        }
        Ok(())
    }

    pub(super) fn gameplay_glyph_reserve(
        &self,
        id: WidgetId,
        values: &BTreeMap<String, GameplayValue>,
    ) -> usize {
        self.gameplay_labels
            .iter()
            .find(|label| label.widget == id)
            .and_then(|label| {
                let value = values.get(&label.variable)?;
                Some(label.prefix.bytes().filter(u8::is_ascii_graphic).count() + value_width(value))
            })
            .unwrap_or(0)
    }

    pub(crate) fn update_gameplay_labels(
        &self,
        ui: &mut RuntimeUi,
        scene: Option<&EntityScene>,
        runtime: Option<&Runtime>,
    ) -> Result<()> {
        if self.gameplay_labels.is_empty() {
            return Ok(());
        }
        let active = runtime.and_then(Runtime::gameplay_values);
        for label in &self.gameplay_labels {
            let value = active
                .as_deref()
                .and_then(|values| values.get(&label.variable))
                .or_else(|| scene?.gameplay_values.get(&label.variable))
                .with_context(|| format!("missing gameplay variable {:?}", label.variable))?;
            if ui.gameplay_values.get(&label.widget) != Some(value) {
                let prefix = &label.prefix;
                let text = match value {
                    GameplayValue::Integer(value) => format!("{prefix}{value}"),
                    GameplayValue::Number(value) => {
                        format!("{prefix}{}", number_label(value.get()))
                    }
                    GameplayValue::Toggle(value) => {
                        format!("{prefix}{}", if *value { "ON" } else { "OFF" })
                    }
                    GameplayValue::Text(value) => format!("{prefix}{value}"),
                    GameplayValue::Items(_) => anyhow::bail!(
                        "gameplay label widget {} requires a scalar variable",
                        label.widget
                    ),
                };
                ui.menu.set_label(label.widget, text)?;
                ui.gameplay_values.insert(label.widget, value.clone());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use zeph_rhi::MAX_VERTICES;

    use crate::{geometry::QUAD_VERTICES, runtime_ui::validate_world_budget};

    use super::*;

    fn root() -> Result<UiRoot> {
        Ok(serde_json::from_str(
            r#"{
                "document":"ui/hud",
                "font":"texture/canvas-font",
                "integer_labels":[{"widget":2,"variable":"score","prefix":"SCORE "}]
            }"#,
        )?)
    }

    fn document() -> Result<Document> {
        Document::from_json(
            br#"{
                "schema_version":1,
                "nodes":[
                    {"id":1,"kind":{"type":"panel"},"style":"container"},
                    {"id":2,"parent":1,"kind":{"type":"label"}}
                ]
            }"#,
        )
    }

    #[test]
    fn integer_hud_binding_rejects_missing_variables_conflicts_and_non_hud_labels() -> Result<()> {
        let mut root = root()?;
        let mut document = document()?;
        let mut scene = EntityScene::default();
        assert!(
            root.validate_gameplay_variables(&scene.gameplay_values)
                .is_err()
        );
        scene
            .gameplay_values
            .insert("score".into(), GameplayValue::Integer(5));
        root.validate_gameplay_variables(&scene.gameplay_values)?;
        root.validate_gameplay_widgets(&document)?;

        root.gameplay_labels.push(root.gameplay_labels[0].clone());
        assert!(
            root.validate_gameplay_variables(&scene.gameplay_values)
                .is_err()
        );
        root.gameplay_labels.pop();
        root.player_settings = Some(super::super::PlayerSettingsLabels {
            detail: 2,
            status: 3,
            confirmation: 4,
            preset: None,
        });
        assert!(
            root.validate_gameplay_variables(&scene.gameplay_values)
                .is_err()
        );
        root.player_settings = None;
        root.gameplay_labels[0].prefix = "X".repeat(MAX_LABEL_BYTES - INTEGER_GLYPHS + 1);
        assert!(
            root.validate_gameplay_variables(&scene.gameplay_values)
                .is_err()
        );

        document.nodes[0].layer = Some(Layer::Pause);
        assert!(root.validate_gameplay_widgets(&document).is_err());
        document.nodes[0].layer = Some(Layer::Hud);
        document.nodes[1].kind = Widget::Panel;
        assert!(root.validate_gameplay_widgets(&document).is_err());
        Ok(())
    }

    #[test]
    fn integer_hud_binding_reserves_signed_width_and_refreshes_only_on_change() -> Result<()> {
        let root = root()?;
        let document = document()?;
        let mut scene = EntityScene::default();
        scene
            .gameplay_values
            .insert("score".into(), GameplayValue::Integer(5));
        let world_limit = MAX_VERTICES - ("SCORE".len() + INTEGER_GLYPHS) * QUAD_VERTICES;
        validate_world_budget(
            &document,
            world_limit,
            None,
            Some((&root, &scene.gameplay_values)),
        )?;
        assert!(
            validate_world_budget(
                &document,
                world_limit + 1,
                None,
                Some((&root, &scene.gameplay_values))
            )
            .is_err()
        );

        let mut ui = RuntimeUi::new(document, &HashMap::new(), false)?;
        root.update_gameplay_labels(&mut ui, Some(&scene), None)?;
        assert_eq!(ui.menu.ui().document().nodes[1].text, "SCORE 5");
        let mut runtime = Runtime::default();
        runtime.set_initial_gameplay_values(BTreeMap::from([(
            "score".into(),
            GameplayValue::Integer(i32::MIN),
        )]))?;
        root.update_gameplay_labels(&mut ui, Some(&scene), Some(&runtime))?;
        assert_eq!(ui.menu.ui().document().nodes[1].text, "SCORE -2147483648");
        let revision = ui.menu.ui().paint_revision();
        root.update_gameplay_labels(&mut ui, Some(&scene), Some(&runtime))?;
        assert_eq!(ui.menu.ui().paint_revision(), revision);
        Ok(())
    }

    #[test]
    fn text_binding_reserves_the_longest_future_value() -> Result<()> {
        let root = root()?;
        let document = document()?;
        let mut scene = EntityScene::default();
        scene
            .gameplay_values
            .insert("score".into(), GameplayValue::Text(String::new()));
        let world_limit = MAX_VERTICES - ("SCORE".len() + MAX_GAMEPLAY_TEXT_BYTES) * QUAD_VERTICES;
        validate_world_budget(
            &document,
            world_limit,
            None,
            Some((&root, &scene.gameplay_values)),
        )?;
        assert!(
            validate_world_budget(
                &document,
                world_limit + 1,
                None,
                Some((&root, &scene.gameplay_values))
            )
            .is_err()
        );
        let mut ui = RuntimeUi::new(document, &HashMap::new(), false)?;
        let mut runtime = Runtime::default();
        runtime.set_initial_gameplay_values(BTreeMap::from([(
            "score".into(),
            GameplayValue::Text("X".repeat(MAX_GAMEPLAY_TEXT_BYTES)),
        )]))?;
        root.update_gameplay_labels(&mut ui, Some(&scene), Some(&runtime))?;
        assert_eq!(
            ui.menu.ui().document().nodes[1].text,
            format!("SCORE {}", "X".repeat(64))
        );
        Ok(())
    }
}
