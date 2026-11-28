use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_scene::Runtime;
use zeph_ui::{Document, MAX_NODES, WidgetId, menu::Menu};

use crate::{GameplayValue, Scene};

use super::UiRoot;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GameplayVisibility {
    pub(crate) widget: WidgetId,
    pub(crate) variable: String,
    pub(crate) visible_when: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplayVisibilityBinding {
    pub variable: String,
    pub visible_when: bool,
}

impl Scene {
    pub fn gameplay_visibility(&self, widget: WidgetId) -> Option<GameplayVisibilityBinding> {
        let binding = self
            .effective_runtime_ui()?
            .gameplay_visibility
            .iter()
            .find(|binding| binding.widget == widget)?;
        Some(GameplayVisibilityBinding {
            variable: binding.variable.clone(),
            visible_when: binding.visible_when,
        })
    }
}

impl UiRoot {
    pub(crate) fn set_gameplay_visibility(
        &mut self,
        widget: WidgetId,
        binding: Option<GameplayVisibilityBinding>,
    ) {
        let index = self
            .gameplay_visibility
            .iter()
            .position(|binding| binding.widget == widget);
        match (index, binding) {
            (Some(index), None) => {
                self.gameplay_visibility.remove(index);
            }
            (None, None) => {}
            (index, Some(binding)) => {
                let binding = GameplayVisibility {
                    widget,
                    variable: binding.variable,
                    visible_when: binding.visible_when,
                };
                if let Some(index) = index {
                    self.gameplay_visibility[index] = binding;
                } else {
                    self.gameplay_visibility.push(binding);
                }
            }
        }
    }

    pub(crate) fn validate_gameplay_visibility(
        &self,
        values: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        ensure!(
            self.gameplay_visibility.len() <= MAX_NODES,
            "too many runtime UI gameplay visibility bindings"
        );
        let mut widgets = HashSet::new();
        for binding in &self.gameplay_visibility {
            let id = binding.widget;
            ensure!(
                id != 0 && widgets.insert(id),
                "runtime UI gameplay visibility widget {id} must be distinct and nonzero"
            );
            ensure!(
                matches!(
                    values.get(&binding.variable),
                    Some(GameplayValue::Toggle(_))
                ),
                "runtime UI gameplay visibility widget {id} needs a declared Toggle variable named {:?}",
                binding.variable
            );
        }
        Ok(())
    }

    pub(super) fn validate_gameplay_visibility_widgets(&self, document: &Document) -> Result<()> {
        if self.gameplay_visibility.is_empty() {
            return Ok(());
        }
        let widgets: HashSet<_> = document.nodes.iter().map(|node| node.id).collect();
        for binding in &self.gameplay_visibility {
            ensure!(
                widgets.contains(&binding.widget),
                "runtime UI gameplay visibility widget {} is missing. Remove its binding before deleting it",
                binding.widget
            );
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Visibility {
    bindings: Vec<GameplayVisibility>,
    hidden: Vec<WidgetId>,
}

impl Visibility {
    pub(super) fn new(bindings: &[GameplayVisibility]) -> Self {
        let mut bindings = bindings.to_vec();
        bindings.sort_unstable_by_key(|binding| binding.widget);
        Self {
            hidden: Vec::with_capacity(bindings.len()),
            bindings,
        }
    }

    pub(super) fn is_bound(&self) -> bool {
        !self.bindings.is_empty()
    }

    pub(super) fn sync(&mut self, menu: &mut Menu, runtime: Option<&Runtime>) {
        if !self.is_bound() {
            return;
        }
        let values = runtime.and_then(Runtime::gameplay_values);
        self.hidden.clear();
        for binding in &self.bindings {
            let value = values
                .as_deref()
                .and_then(|values| values.get(&binding.variable));
            if value != Some(&GameplayValue::Toggle(binding.visible_when)) {
                self.hidden.push(binding.widget);
            }
        }
        menu.set_runtime_hidden(&self.hidden);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};
    use zeph_rhi::Extent;
    use zeph_ui::{
        Layer,
        menu::{Command, PointerPhase},
    };

    use crate::{Project, SceneRenderer};

    use super::*;

    const SIZE: Extent = Extent {
        width: 400,
        height: 240,
    };

    fn manifest() -> Value {
        let actions = json!({
            "gameplay/hide": {"variable":"game/visible", "action":{"type":"set", "value":false}},
            "gameplay/show": {"variable":"game/visible", "action":{"type":"set", "value":true}}
        });
        json!({
            "version": 1, "title": "Visibility", "default_scene": "first",
            "game_variables": {"visible": true},
            "scenes": [
                {"id":"first", "title":"First", "background":[0,0,0],
                 "geometry":{"type":"entities","entities":[], "gameplay_values":{"local":false}},
                 "runtime_ui":{
                    "document":"ui/visibility", "font":"texture/canvas-font",
                    "gameplay_actions": actions,
                    "gameplay_visibility":[
                        {"widget":2,"variable":"game/visible","visible_when":true},
                        {"widget":6,"variable":"game/visible","visible_when":true},
                        {"widget":7,"variable":"local","visible_when":true},
                        {"widget":8,"variable":"local","visible_when":false}
                    ]
                 }},
                {"id":"second", "title":"Second", "background":[0,0,0],
                 "geometry":{"type":"entities","entities":[]},
                 "runtime_ui":{
                    "document":"ui/visibility", "font":"texture/canvas-font",
                    "gameplay_actions": actions,
                    "gameplay_visibility":[{"widget":5,"variable":"game/visible","visible_when":true}]
                 }}
            ],
            "runtime_ui_overrides":{
                "ui/visibility":{
                    "schema_version":3, "startup_layer":"title", "layers":[{"layer":"title","focus":3}],
                    "nodes":[
                        {"id":1,"layer":"title","kind":{"type":"panel"},
                         "layout":{"flow":"column","scroll_y":true,"gap":2,"size":[200,100]}},
                        {"id":2,"parent":1,"kind":{"type":"panel"},"layout":{"size":[180,24]}},
                        {"id":3,"parent":2,"text":"Target","layout":{"size":[180,24]},
                         "kind":{"type":"button","intent":{"host_action":{"id":"gameplay/hide"}}}},
                        {"id":4,"parent":1,"text":"Hide","layout":{"size":[180,24]},
                         "kind":{"type":"button","intent":{"host_action":{"id":"gameplay/hide"}}}},
                        {"id":5,"parent":1,"text":"Show","layout":{"size":[180,24]},
                         "kind":{"type":"button","intent":{"host_action":{"id":"gameplay/show"}}}},
                        {"id":6,"layer":"title","kind":{"type":"label"},"hidden":true,"text":"Authored",
                         "layout":{"offset":[220,0],"size":[120,24]}},
                        {"id":7,"layer":"title","kind":{"type":"label"},"text":"Local true",
                         "layout":{"offset":[220,28],"size":[120,24]}},
                        {"id":8,"layer":"title","kind":{"type":"label"},"text":"Local false",
                         "layout":{"offset":[220,56],"size":[120,24]}},
                        {"id":9,"parent":1,"kind":{"type":"panel"},"layout":{"size":[180,80]}}
                    ]
                }
            }
        })
    }

    fn project(manifest: &Value) -> Result<Project> {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    }

    fn point(scene: &SceneRenderer, widget: WidgetId) -> Option<[f32; 2]> {
        let rect = scene
            .menu()?
            .ui()
            .items()
            .iter()
            .find(|item| item.id == widget)?
            .rect;
        Some(std::array::from_fn(|axis| {
            f32::midpoint(rect.min[axis], rect.max[axis])
        }))
    }

    fn pointer(
        scene: &mut SceneRenderer,
        id: u64,
        phase: PointerPhase,
        position: [f32; 2],
    ) -> Result<()> {
        scene.menu_mut().unwrap().command(Command::Pointer {
            id,
            phase,
            position,
        })?;
        Ok(())
    }

    fn click(scene: &mut SceneRenderer, widget: WidgetId) -> Result<bool> {
        let position = point(scene, widget).unwrap();
        pointer(scene, 2, PointerPhase::Down, position)?;
        pointer(scene, 2, PointerPhase::Up, position)?;
        scene.dispatch_gameplay_ui_actions()
    }

    #[test]
    fn inherited_ui_keeps_game_state_across_scene_changes() -> Result<()> {
        let mut source = manifest();
        let scenes = source["scenes"].as_array_mut().unwrap();
        let mut shared = scenes[0]["runtime_ui"].take();
        shared["gameplay_visibility"] = json!([
            {"widget":2,"variable":"game/visible","visible_when":true}
        ]);
        scenes[0].as_object_mut().unwrap().remove("runtime_ui");
        scenes[1].as_object_mut().unwrap().remove("runtime_ui");
        let mut cutscene = scenes[1].clone();
        cutscene["id"] = json!("cutscene");
        cutscene["runtime_ui_mode"] = json!("disabled");
        scenes.push(cutscene);
        source["default_runtime_ui"] = shared;

        let project = project(&source)?;
        let mut first = SceneRenderer::new(&project, 0)?;
        first.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert!(point(&first, 3).is_some());
        assert!(click(&mut first, 3)?);
        assert!(point(&first, 3).is_none());

        let mut cutscene = SceneRenderer::new(&project, 2)?;
        cutscene.continue_gameplay_from(&first);
        assert!(cutscene.menu().is_none());

        let mut next = SceneRenderer::new(&project, 1)?;
        next.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert!(point(&next, 3).is_some());
        next.continue_gameplay_from(&cutscene);
        assert!(point(&next, 3).is_none());
        assert!(click(&mut next, 5)?);
        assert!(point(&next, 3).is_some());
        Ok(())
    }

    #[test]
    fn gameplay_visibility_reflows_paint_and_input_on_change() -> Result<()> {
        let project = project(&manifest())?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let vertices = scene
            .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
            .vertex_count();
        let target = point(&scene, 3).unwrap();
        let show = point(&scene, 5).unwrap();
        assert_eq!(scene.menu().unwrap().ui().focus(), Some(3));
        assert!(point(&scene, 6).is_none());
        assert!(point(&scene, 7).is_none());
        assert!(point(&scene, 8).is_some());

        pointer(&mut scene, 1, PointerPhase::Down, target)?;
        assert!(scene.menu().unwrap().ui().captures(1));
        let before = scene.menu().unwrap().ui().layout_revision();
        scene.menu_mut().unwrap().command(Command::Activate)?;
        assert!(scene.dispatch_gameplay_ui_actions()?);
        let ui = scene.menu().unwrap().ui();
        assert_eq!(ui.layout_revision(), before + 1);
        assert_eq!(ui.focus(), Some(4));
        assert!(!ui.captures(1));
        assert_ne!(ui.hit_test(target), Some(3));
        assert!(point(&scene, 2).is_none());
        assert!(point(&scene, 3).is_none());
        assert!(point(&scene, 5).unwrap()[1] < show[1]);
        assert!(
            scene
                .frame_at_current_pose(&project, SIZE, Duration::ZERO)?
                .vertex_count()
                < vertices
        );
        assert_eq!(scene.menu().unwrap().ui().layout_revision(), before + 1);

        let mut next = SceneRenderer::new(&project, 1)?;
        next.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert!(point(&next, 7).is_some());
        assert!(point(&next, 5).is_some());
        next.continue_gameplay_from(&scene);
        assert!(point(&next, 3).is_some());
        assert!(point(&next, 5).is_none());

        assert!(click(&mut scene, 5)?);
        assert_eq!(point(&scene, 3), Some(target));
        pointer(&mut scene, 1, PointerPhase::Up, target)?;
        assert!(!scene.dispatch_gameplay_ui_actions()?);
        assert!(point(&scene, 6).is_none());

        scene.menu_mut().unwrap().set_hidden(3, true)?;
        assert!(click(&mut scene, 4)?);
        assert!(click(&mut scene, 5)?);
        assert!(point(&scene, 3).is_none());
        scene.menu_mut().unwrap().set_hidden(3, false)?;
        assert!(point(&scene, 3).is_some());
        let document = scene.menu().unwrap().ui().document();
        assert!(
            !document
                .nodes
                .iter()
                .find(|node| node.id == 7)
                .unwrap()
                .hidden
        );

        let preview = Some((Layer::named("title")?, [0.0; 4]));
        let menu = scene.menu_mut().unwrap();
        menu.set_preview(preview);
        menu.set_preview_expanded_sections(false);
        scene.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert!(point(&scene, 7).is_some());
        scene.menu_mut().unwrap().set_preview(None);
        scene.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert!(point(&scene, 7).is_none());

        let mut authored = SceneRenderer::authored(&project, 0)?;
        authored.menu_mut().unwrap().set_preview(preview);
        authored.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        assert!(point(&authored, 7).is_some());
        assert!(point(&authored, 6).is_none());
        Ok(())
    }

    #[test]
    fn gameplay_visibility_manifest_requires_declared_toggles_and_existing_widgets() -> Result<()> {
        fn bindings(manifest: &mut Value, index: usize) -> &mut Value {
            &mut manifest["scenes"][index]["runtime_ui"]["gameplay_visibility"]
        }

        let original = manifest();
        let mut invalid = original.clone();
        bindings(&mut invalid, 1)[0]["variable"] = json!("local");
        assert!(format!("{:#}", project(&invalid).unwrap_err()).contains("declared Toggle"));
        let mut invalid = original.clone();
        invalid["game_variables"]["visible"] = json!(1);
        assert!(format!("{:#}", project(&invalid).unwrap_err()).contains("declared Toggle"));
        let mut invalid = original.clone();
        bindings(&mut invalid, 0)[0]["widget"] = json!(6);
        assert!(format!("{:#}", project(&invalid).unwrap_err()).contains("distinct and nonzero"));
        let mut invalid = original.clone();
        bindings(&mut invalid, 0)[0]["widget"] = json!(99);
        assert!(format!("{:#}", project(&invalid).unwrap_err()).contains("widget 99 is missing"));
        let mut invalid = original;
        bindings(&mut invalid, 0)[0]["unexpected"] = json!(true);
        assert!(format!("{:#}", project(&invalid).unwrap_err()).contains("unknown field"));
        Ok(())
    }
}
