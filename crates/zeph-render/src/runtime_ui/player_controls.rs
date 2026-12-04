use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_ui::{Document, Intent, Layer, Node, Widget, WidgetId};

const ACTIONS: [&str; 2] = ["controls/capture", "controls/reset"];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerControls {
    pub page: Layer,
    pub bindings: WidgetId,
    pub status: WidgetId,
}

impl PlayerControls {
    pub(super) fn validate_reference(self) -> Result<()> {
        ensure!(
            matches!(self.page, Layer::Named(_)),
            "player controls require a named page"
        );
        ensure!(
            self.bindings != 0 && self.status != 0 && self.bindings != self.status,
            "player controls require distinct nonzero widget IDs"
        );
        Ok(())
    }

    pub(crate) fn is_action(id: &str) -> bool {
        ACTIONS.contains(&id)
    }

    pub(crate) fn validate(self, document: &Document) -> Result<()> {
        let page = document
            .layer_config(self.page)
            .with_context(|| format!("player controls page {} is missing", self.page.as_str()))?;
        let policy = page.policy.unwrap_or_else(|| self.page.default_policy());
        ensure!(
            policy.pause_simulation
                && policy.capture_gameplay
                && policy.capture_pointer
                && policy.capture_navigation,
            "player controls page must pause simulation and capture gameplay, pointer and navigation"
        );
        let mut bindings = false;
        let mut status = false;
        let mut actions = [false; ACTIONS.len()];
        document.visit_widgets(|node, layer| {
            if layer != self.page {
                return;
            }
            if node.id == self.bindings {
                bindings = matches!(
                    node.kind,
                    Widget::ItemList {
                        variable: None,
                        selection: None,
                        filter: None,
                        ..
                    }
                ) && enabled(document, node);
            }
            if node.id == self.status {
                status = matches!(node.kind, Widget::Label | Widget::ShapedLabel { .. })
                    && enabled(document, node);
            }
            if let Widget::Button {
                intent: Intent::HostAction { id },
            } = &node.kind
                && let Some(index) = ACTIONS.iter().position(|action| *action == id.as_str())
            {
                actions[index] |= enabled(document, node);
            }
        })?;
        ensure!(
            bindings,
            "player controls bindings widget {} must be an unbound item list visible on the controls page",
            self.bindings
        );
        ensure!(
            status,
            "player controls status widget {} must be a label visible on the controls page",
            self.status
        );
        for (action, enabled) in ACTIONS.into_iter().zip(actions) {
            ensure!(
                enabled,
                "player controls page needs an enabled {action} button"
            );
        }
        Ok(())
    }
}

fn enabled<'a>(document: &'a Document, mut node: &'a Node) -> bool {
    loop {
        if node.disabled || node.hidden {
            return false;
        }
        let Some(parent) = node.parent else {
            return true;
        };
        node = document
            .nodes
            .iter()
            .find(|node| node.id == parent)
            .expect("validated UI parent");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::Project;

    const SAMPLE: &[u8] =
        include_bytes!("../../../../projects/showcase/player-controls.project.json");
    const UI: &[u8] =
        include_bytes!("../../../../projects/showcase/assets/ui/player-controls.json");

    fn manifest() -> Result<Value> {
        let mut manifest: Value = serde_json::from_slice(SAMPLE)?;
        manifest["runtime_ui_overrides"] = json!({
            "ui/player-controls": serde_json::from_slice::<Value>(UI)?
        });
        Ok(manifest)
    }

    fn widget(document: &mut Value, id: WidgetId) -> &mut Value {
        document["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|node| node["id"] == id)
            .unwrap()
    }

    #[test]
    fn player_controls_validate_the_showcase_opt_in() -> Result<()> {
        let project = Project::read_manifest(serde_json::to_vec(&manifest()?)?.as_slice())?;
        let scene = &project.scenes[project.scene_index(None)?];
        assert_eq!(
            scene.player_controls(),
            Some(PlayerControls {
                page: Layer::named("controls")?,
                bindings: 23,
                status: 25,
            })
        );
        let map = project.input_map();
        assert_eq!(map.named_actions[0].as_str(), "signal_beacon");
        let defaults = zeph_input::ActionMap::default();
        assert!(map.bindings.starts_with(&defaults.bindings));
        assert_eq!(map.bindings.len(), defaults.bindings.len() + 1);
        Ok(())
    }

    #[test]
    fn player_controls_reject_invalid_pages_widgets_and_actions() -> Result<()> {
        let seed = manifest()?;
        for (edit, expected) in [
            ("missing page", "controls page missing is missing"),
            ("nonmodal page", "must pause simulation and capture"),
            ("bound list", "must be an unbound item list"),
            (
                "status on hud",
                "must be a label visible on the controls page",
            ),
            (
                "hidden status",
                "must be a label visible on the controls page",
            ),
            ("hidden capture", "needs an enabled controls/capture button"),
            (
                "wrong page",
                "action controls/reset requires its player controls page",
            ),
            (
                "out of scope",
                "action controls/capture requires its player controls page",
            ),
        ] {
            let mut candidate = seed.clone();
            let root = &mut candidate["scenes"][0]["runtime_ui"];
            match edit {
                "missing page" => root["player_controls"]["page"] = json!("missing"),
                "status on hud" => root["player_controls"]["status"] = json!(3),
                "out of scope" => {
                    root.as_object_mut().unwrap().remove("player_controls");
                }
                _ => {
                    let document = &mut candidate["runtime_ui_overrides"]["ui/player-controls"];
                    match edit {
                        "nonmodal page" => {
                            document["layers"][2]["policy"] = json!({
                                "pause_simulation": true,
                                "capture_gameplay": true,
                                "capture_navigation": true,
                            });
                        }
                        "bound list" => {
                            widget(document, 23)["kind"]["selection"] = json!("game/selection");
                        }
                        "hidden capture" => widget(document, 27)["hidden"] = json!(true),
                        "hidden status" => widget(document, 26)["hidden"] = json!(true),
                        "wrong page" => {
                            let mut button = widget(document, 28).clone();
                            button["id"] = json!(30);
                            button["parent"] = json!(11);
                            button.as_object_mut().unwrap().remove("navigation");
                            document["nodes"].as_array_mut().unwrap().push(button);
                        }
                        _ => unreachable!(),
                    }
                }
            }
            let error = Project::read_manifest(serde_json::to_vec(&candidate)?.as_slice())
                .expect_err("invalid player controls manifest");
            assert!(format!("{error:#}").contains(expected), "{edit}: {error:#}");
        }
        Ok(())
    }
}
