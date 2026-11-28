use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, ensure};
use zeph_gameplay::{UiWidgetState, valid_gameplay_name};
use zeph_scene::Runtime;
use zeph_ui::{Document, WidgetId, menu::Menu};

use crate::Scene;

pub fn valid_script_widget_name(name: &str) -> bool {
    valid_gameplay_name(name.as_bytes())
}

impl Scene {
    pub fn script_widgets(&self) -> impl Iterator<Item = (&str, WidgetId)> {
        self.effective_runtime_ui()
            .into_iter()
            .flat_map(|root| root.script_widgets.iter())
            .map(|(name, &id)| (name.as_str(), id))
    }

    pub fn script_widget_name(&self, widget: WidgetId) -> Option<&str> {
        self.script_widgets()
            .find_map(|(name, id)| (id == widget).then_some(name))
    }
}

pub(super) fn validate(targets: &BTreeMap<String, WidgetId>, document: &Document) -> Result<()> {
    let mut widgets = HashSet::new();
    for (name, &id) in targets {
        ensure!(
            valid_script_widget_name(name),
            "invalid script widget name {name:?}"
        );
        ensure!(
            widgets.insert(id),
            "widget {id} has more than one script name"
        );
        ensure!(
            document.nodes.iter().any(|node| node.id == id),
            "script widget {name:?} targets missing widget {id}. Remove its script name before deleting it"
        );
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct ScriptWidgets {
    targets: BTreeMap<String, WidgetId>,
    revision: Option<u64>,
}

impl ScriptWidgets {
    pub(super) fn bind(
        &mut self,
        targets: &BTreeMap<String, WidgetId>,
        menu: &mut Menu,
        runtime: &mut Runtime,
    ) -> Result<()> {
        let document = menu.ui().document();
        let mut flags = Vec::with_capacity(targets.len());
        let states = targets
            .iter()
            .map(|(name, id)| {
                let node = document
                    .nodes
                    .iter()
                    .find(|node| node.id == *id)
                    .expect("validated script widget");
                flags.push((*id, node.hidden, node.disabled));
                (
                    name.clone(),
                    UiWidgetState {
                        visible: !node.hidden,
                        enabled: !node.disabled,
                    },
                )
            })
            .collect();
        runtime.set_initial_ui_widgets(states)?;
        menu.bind_script_widget_flags(&flags)?;
        self.targets.clone_from(targets);
        Ok(())
    }

    pub(super) fn sync(&mut self, menu: &mut Menu, runtime: Option<&Runtime>) {
        if self.targets.is_empty() {
            return;
        }
        let Some((revision, states)) = runtime.and_then(Runtime::ui_widget_states) else {
            return;
        };
        if self.revision == Some(revision) {
            return;
        }
        self.revision = Some(revision);
        menu.apply_script_widget_flags(self.targets.iter().map(|(name, &id)| {
            let state = states.get(name).expect("bound script widget");
            (id, !state.visible, !state.enabled)
        }));
    }
}

#[cfg(all(test, feature = "luau"))]
mod tests {
    use std::{fs, path::Path, time::Duration};

    use serde_json::json;
    use zeph_rhi::Extent;
    use zeph_ui::menu::{Command, PointerPhase};

    use super::*;
    use crate::{Project, SceneRenderer};

    #[test]
    fn script_widget_flags_reflow_live_hud_and_reset_per_scene() -> Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path();
        let atlas = Path::new("assets/texture/canvas-font.zasset");
        fs::create_dir_all(project.join(atlas.parent().unwrap()))?;
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../projects/showcase")
                .join(atlas),
            project.join(atlas),
        )?;
        fs::create_dir_all(project.join("assets/script"))?;
        fs::write(
            project.join("assets/script/ui.luau"),
            r#"
return function(tick, actors, speed, props, gameplay)
    local panel = gameplay.ui.panel
    if not panel then return {} end
    if panel.visible then
        return {}, { ui = { panel = { visible = false }, button = { enabled = false } } }
    end
    return {}, { ui = { panel = { visible = true } } }
end
"#,
        )?;
        let source = json!({
            "version":1,"title":"Script widgets","default_scene":"test",
            "scenes":[{"id":"test","title":"Test","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"logic","name":"Logic",
                    "components":[{"type":"zeph/luau-script","version":1,"fields":{"source":"script/ui"}}]}]},
                "runtime_ui":{"document":"ui/test","font":"texture/canvas-font",
                    "script_widgets":{"panel":1,"button":2}}
            }],
            "runtime_ui_overrides":{"ui/test":{"schema_version":3,"startup_layer":"inventory",
                "layers":[{"layer":"inventory","focus":2}],"nodes":[
                    {"id":1,"layer":"inventory","kind":{"type":"panel"},"layout":{"size":[200,200]}},
                    {"id":2,"parent":1,"text":"Inventory","kind":{"type":"button",
                        "intent":{"host_action":{"id":"scene/quit"}}}}
                ]}}
        });
        fs::write(project.join("project.json"), serde_json::to_vec(&source)?)?;
        let project = Project::load(project)?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let size = Extent {
            width: 400,
            height: 240,
        };
        scene.frame_at_current_pose(&project, size, Duration::ZERO)?;
        let menu = scene.menu_mut().unwrap();
        let rect = menu
            .ui()
            .items()
            .iter()
            .find(|item| item.id == 2)
            .unwrap()
            .rect;
        let position = std::array::from_fn(|axis| f32::midpoint(rect.min[axis], rect.max[axis]));
        menu.command(Command::Pointer {
            id: 1,
            phase: PointerPhase::Down,
            position,
        })?;
        assert!(menu.ui().captures(1));
        let before = menu.ui().layout_revision();
        scene.frame_at_current_pose(&project, size, Duration::from_millis(17))?;
        let ui = scene.menu().unwrap().ui();
        assert_eq!(ui.layout_revision(), before + 1);
        assert!(ui.items().is_empty());
        assert!(!ui.captures(1));
        assert!(scene.entity_script_fault("logic").is_none());
        scene.frame_at_current_pose(&project, size, Duration::from_millis(34))?;
        let ui = scene.menu().unwrap().ui();
        assert!(ui.items().iter().any(|item| item.id == 2 && !item.enabled));
        assert_eq!(ui.hit_test(position), None);
        scene.menu_mut().unwrap().set_hidden(1, true)?;
        scene.frame_at_current_pose(&project, size, Duration::from_millis(68))?;
        assert!(scene.menu().unwrap().ui().items().is_empty());
        scene.menu_mut().unwrap().set_hidden(1, false)?;
        assert!(
            scene
                .menu()
                .unwrap()
                .ui()
                .items()
                .iter()
                .any(|item| item.id == 2 && !item.enabled)
        );
        let mut restarted = SceneRenderer::new(&project, 0)?;
        restarted.continue_gameplay_from(&scene);
        restarted.frame_at_current_pose(&project, size, Duration::ZERO)?;
        assert!(
            restarted
                .menu()
                .unwrap()
                .ui()
                .items()
                .iter()
                .any(|item| item.id == 2 && item.enabled)
        );
        Ok(())
    }
}
