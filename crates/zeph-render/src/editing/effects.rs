use crate::{EntityScene, Project};

use super::changes::Change;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneEditEffects {
    pub physics: bool,
    pub lighting: bool,
    pub entities: bool,
    pub runtime_ui: bool,
}

impl SceneEditEffects {
    pub(super) fn include(
        &mut self,
        project: &Project,
        change: &Change,
        scene: usize,
        changed: impl FnOnce() -> bool,
    ) {
        let current = &project.scenes[scene];
        let effect = match *change {
            Change::PhysicsCollider(index, ..)
            | Change::ColliderFilter(index, ..)
            | Change::PhysicsHinges(index, ..)
            | Change::PhysicsConstraints(index, ..)
                if scene == index =>
            {
                &mut self.physics
            }
            Change::LightingSettings(index, ..) if scene == index => &mut self.lighting,
            Change::Entities(index, ..)
            | Change::EntityName(index, ..)
            | Change::ScriptVisualPointerEvents(index, ..)
            | Change::WorldSelection(index, ..)
            | Change::Transform(index, ..)
            | Change::ConvertedScene(index, ..)
                if scene == index =>
            {
                &mut self.entities
            }
            Change::AnimationGraph {
                ref id,
                ref entities,
                ..
            } if entities.as_ref().is_some_and(|(index, _)| *index == scene)
                || current
                    .entities()
                    .is_some_and(|entities| super::animation_graphs::uses(entities, id)) =>
            {
                &mut self.entities
            }
            Change::BehaviorGraph { ref entities, .. }
                if entities.iter().any(|(index, _)| *index == scene) =>
            {
                &mut self.entities
            }
            Change::RuntimeUi(ref id, _) if current.runtime_ui_id() == Some(id) => {
                &mut self.runtime_ui
            }
            Change::LinkedRuntimeUi(ref change)
                if current
                    .runtime_ui_id()
                    .is_some_and(|id| change.document_differs(project, id)) =>
            {
                &mut self.runtime_ui
            }
            Change::RuntimeUiAttachment(ref binding) if scene == binding.scene => {
                &mut self.runtime_ui
            }
            Change::FinishMarker(index, _) if scene == index => {
                if changed() {
                    self.entities = true;
                    self.runtime_ui = true;
                }
                return;
            }
            Change::GameVariables(_)
                if current
                    .runtime_ui_id()
                    .and_then(|id| project.runtime_ui(id))
                    .is_some_and(|document| {
                        crate::runtime_ui::item_lists::bindings(document).any(|binding| {
                            binding
                                .variables()
                                .any(|name| name.starts_with(zeph_gameplay::GAME_VARIABLE_PREFIX))
                        })
                    }) =>
            {
                &mut self.runtime_ui
            }
            Change::DefaultRuntimeUi(_)
                if current.runtime_ui_mode() == crate::RuntimeUiMode::Inherit =>
            {
                &mut self.runtime_ui
            }
            Change::GameplayValues(index, ..)
            | Change::HudGameplayLabels(index, ..)
            | Change::GameplayVisibility(index, ..)
                if scene == index =>
            {
                &mut self.runtime_ui
            }
            Change::Prefabs(_, ref scenes) => {
                let saved = scenes
                    .iter()
                    .find(|(index, _)| *index == scene)
                    .map(|(_, scene)| scene);
                self.include_linked(current.entities(), saved);
                return;
            }
            Change::RecipePackages(ref package) => {
                self.include_linked(current.entities(), package.saved_entities(scene));
                return;
            }
            _ => return,
        };
        if !*effect {
            *effect = changed();
        }
    }

    fn include_linked(&mut self, current: Option<&EntityScene>, saved: Option<&EntityScene>) {
        if !self.entities {
            self.entities = saved.is_some_and(|saved| current != Some(saved));
        }
    }

    pub(super) fn for_history(project: &Project, changes: &[Change], scene: Option<usize>) -> Self {
        let mut effects = Self::default();
        if let Some(scene) = scene {
            for change in changes {
                effects.include(project, change, scene, || change.differs(project));
            }
        }
        effects
    }
}
