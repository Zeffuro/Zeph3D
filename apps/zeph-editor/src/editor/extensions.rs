use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_editor::extensions::{
    API_VERSION, ActionOperation, Capability, Contribution, ContributionRole, Descriptor, Registry,
};
use zeph_render::{
    Entity, EntityTransform, EntityVisual,
    editing::{EditCommand, EditSession},
};
use zeph_rhi::AntiAliasing;

use super::{
    Editor,
    appearance::{FontEdit, Settings as AppearanceSettings},
    assets::{BrowserKind, ImportRequest},
    preferences::{Preferences, Values},
    scene_entities,
};

mod offset_tools;
#[cfg(test)]
mod tests;

const CAPABILITIES: &[Capability] = &[
    Capability::Action,
    Capability::Panel,
    Capability::PropertyEditor,
    Capability::Importer,
    Capability::Recipe,
];

const DESCRIPTORS: &[Descriptor] = &[Descriptor {
    owner: "showcase-tools",
    version: 1,
    api: API_VERSION,
    default_enabled: true,
    requires: &[],
    capabilities: CAPABILITIES,
    contributions: &[
        Contribution {
            id: "showcase-tools/insert-marker",
            label: "Insert marker",
            role: ContributionRole::Action {
                operation: ActionOperation::CreateCube {
                    id_prefix: "showcase-marker",
                    name: "Showcase Marker",
                },
            },
        },
        Contribution {
            id: "showcase-tools/register-signal-recipe",
            label: "Register signal recipe",
            role: ContributionRole::Action {
                operation: ActionOperation::RegisterRecipe {
                    contribution: "showcase-tools/signal-recipe",
                },
            },
        },
        Contribution {
            id: "showcase-tools/marker-tools",
            label: "Marker tools",
            role: ContributionRole::Panel,
        },
        Contribution {
            id: "showcase-tools/marker-size",
            label: "Marker size",
            role: ContributionRole::UniformScale {
                entity_prefix: "showcase-marker",
            },
        },
        offset_tools::CONTRIBUTION,
        Contribution {
            id: "showcase-tools/import-glb",
            label: "GLB mesh",
            role: ContributionRole::GlbMeshImporter,
        },
        Contribution {
            id: "showcase-tools/signal-recipe",
            label: "Showcase Signal",
            role: ContributionRole::Recipe {
                source: "signal-display",
                target: "showcase-signal",
            },
        },
    ],
}];

pub(super) struct Extensions {
    preferences: Preferences,
    registry: Registry,
    search: String,
    font_edit: FontEdit,
    property_drafts: BTreeMap<&'static str, PropertyDraft>,
}

struct PropertyDraft {
    scene: String,
    entity: String,
    revision: u64,
    size: f32,
}

impl Extensions {
    pub fn load(root: &Path) -> (Self, Option<anyhow::Error>) {
        let (preferences, error) = Preferences::load(root);
        let registry = Self::registry_for(&preferences.current().enabled_extensions)
            .expect("static extension registrations");
        (
            Self {
                preferences,
                registry,
                search: String::new(),
                font_edit: FontEdit::default(),
                property_drafts: BTreeMap::new(),
            },
            error,
        )
    }

    fn registry_for(requested: &BTreeMap<String, bool>) -> Result<Registry> {
        Registry::new(DESCRIPTORS, CAPABILITIES, requested)
    }

    pub(super) fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn current(&self) -> &Values {
        self.preferences.current()
    }

    pub fn inspect(&self) -> Value {
        json!({
            "api": API_VERSION,
            "extensions": self.registry.status(),
            "active_contributions": self.registry.active().collect::<Vec<_>>(),
        })
    }

    pub fn has_panels(&self) -> bool {
        self.registry
            .active()
            .any(|entry| matches!(entry.role, ContributionRole::Panel))
    }

    pub fn actions(&self) -> impl Iterator<Item = &'static Contribution> + '_ {
        self.registry
            .active()
            .filter(|entry| matches!(entry.role, ContributionRole::Action { .. }))
    }

    fn find(&self, id: &str) -> Result<&'static Contribution> {
        self.registry
            .find(id)
            .with_context(|| format!("Unknown or inactive extension contribution {id:?}"))
    }
}

impl Editor {
    pub(super) fn set_workspace_aa(&mut self, mode: AntiAliasing) -> Result<()> {
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        let mut candidate = self.extensions.current().clone();
        candidate.viewport_anti_aliasing = mode.as_str().into();
        self.extensions.preferences.apply(candidate)?;
        if self.anti_aliasing != mode {
            self.anti_aliasing = mode;
            self.preview_pending = true;
        }
        Ok(())
    }

    pub(super) fn set_workspace_viewport_resolution(
        &mut self,
        mode: super::viewport::ResolutionMode,
    ) -> Result<()> {
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        let mut candidate = self.extensions.current().clone();
        let changed = candidate.viewport_resolution != mode;
        candidate.viewport_resolution = mode;
        self.extensions.preferences.apply(candidate)?;
        if changed {
            self.viewport_resolution = Default::default();
            self.preview_pending = true;
        }
        Ok(())
    }

    pub(super) fn set_workspace_construction_grid(&mut self, enabled: bool) -> Result<()> {
        let mut candidate = self.extensions.current().clone();
        let changed = candidate.construction_grid != enabled;
        candidate.construction_grid = enabled;
        self.extensions.preferences.apply(candidate)?;
        if changed {
            if enabled {
                self.preview_pending = true;
            } else if let Some(preview) = &mut self.preview {
                preview.capture_viewport_projection(false);
            }
        }
        Ok(())
    }

    pub(super) fn set_editor_appearance(&mut self, appearance: AppearanceSettings) -> Result<()> {
        let mut candidate = self.extensions.current().clone();
        if candidate.appearance.font != appearance.font {
            appearance.validate_font()?;
        }
        candidate.appearance = appearance;
        self.extensions.preferences.apply(candidate)
    }

    pub(super) fn set_extension_enabled(&mut self, owner: &str, enabled: bool) -> Result<()> {
        ensure!(
            self.extensions
                .registry
                .status()
                .iter()
                .any(|status| status.owner == owner),
            "Unknown extension {owner:?}"
        );
        let mut candidate = self.extensions.current().clone();
        candidate.enabled_extensions.insert(owner.into(), enabled);
        let registry = Extensions::registry_for(&candidate.enabled_extensions)?;
        if enabled {
            let status = registry
                .status()
                .iter()
                .find(|status| status.owner == owner)
                .expect("known extension");
            ensure!(
                status.active,
                "{}",
                status
                    .reason
                    .as_deref()
                    .unwrap_or("Extension is unavailable")
            );
        }
        self.extensions.preferences.apply(candidate)?;
        self.use_extension_registry(registry);
        Ok(())
    }

    pub(super) fn reset_workspace_preferences(&mut self) -> Result<()> {
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        let mut candidate = self.extensions.current().clone();
        candidate.viewport_anti_aliasing = AntiAliasing::Off.as_str().into();
        candidate.viewport_resolution = Default::default();
        candidate.construction_grid = false;
        candidate.appearance = Default::default();
        for descriptor in DESCRIPTORS {
            candidate.enabled_extensions.remove(descriptor.owner);
        }
        let registry = Extensions::registry_for(&candidate.enabled_extensions)?;
        self.extensions.preferences.reset(candidate)?;
        self.use_extension_registry(registry);
        self.anti_aliasing = AntiAliasing::Off;
        self.viewport_resolution = Default::default();
        self.preview_pending = true;
        Ok(())
    }

    fn use_extension_registry(&mut self, registry: Registry) {
        self.assets
            .cancel_unregistered_import(|id| registry.find(id).is_some());
        self.extensions
            .property_drafts
            .retain(|id, _| registry.find(id).is_some());
        self.extensions.registry = registry;
    }

    pub(super) fn extension_unavailable(&self, entry: &Contribution) -> Option<&'static str> {
        if self.play.active() || self.session.has_active_transaction() {
            return Some("Return to an idle edit session first");
        }
        match entry.role {
            ContributionRole::Action {
                operation: ActionOperation::CreateCube { .. },
            } => scene_entities(&self.session, &self.selected)
                .is_none()
                .then_some("Open a scene with editable entities"),
            ContributionRole::Action {
                operation: ActionOperation::RegisterRecipe { contribution },
            } => {
                let Ok(recipe) = self.extensions.find(contribution) else {
                    return Some("Recipe contribution is inactive");
                };
                let ContributionRole::Recipe { source, target } = recipe.role else {
                    return Some("Invalid recipe contribution");
                };
                let project = self.session.project();
                if project.recipes().contains_key(target) {
                    Some("The recipe already exists in this project")
                } else {
                    (!project.recipes().contains_key(source))
                        .then_some("This project has no signal recipe template")
                }
            }
            _ => Some("This contribution is not an action"),
        }
    }

    pub(super) fn invoke_extension_action(&mut self, id: &str) -> Result<()> {
        let entry = self.extensions.find(id)?;
        if let Some(reason) = self.extension_unavailable(entry) {
            anyhow::bail!("{reason}");
        }
        let ContributionRole::Action { operation } = entry.role else {
            unreachable!("validated extension action");
        };
        let edit = match operation {
            ActionOperation::CreateCube { id_prefix, name } => {
                let scene = scene_entities(&self.session, &self.selected)
                    .context("No editable entity scene")?;
                let id = (1..=scene.entities.len() + 1)
                    .map(|index| format!("{id_prefix}-{index}"))
                    .find(|id| scene.entities.iter().all(|entity| entity.id != *id))
                    .context("No unused marker ID")?;
                EditCommand::CreateEntity {
                    scene: self.selected.clone(),
                    entity: Entity {
                        id,
                        name: name.into(),
                        parent: None,
                        transform: EntityTransform {
                            translation: [0.0, 0.72, 0.0],
                            scale: [0.24; 3],
                            ..Default::default()
                        },
                        visual: Some(EntityVisual::Cube),
                        components: Default::default(),
                    },
                }
            }
            ActionOperation::RegisterRecipe { contribution } => {
                let recipe = self.extensions.find(contribution)?;
                let ContributionRole::Recipe { source, target } = recipe.role else {
                    unreachable!("validated recipe contribution");
                };
                let project = self.session.project();
                let mut definition = project
                    .recipes()
                    .get(source)
                    .context("Missing recipe template")?
                    .clone();
                let inspection = project.inspect_recipe(source)?;
                ensure!(
                    inspection.usable,
                    "Recipe dependencies are unavailable: {inspection:?}"
                );
                definition.title = recipe.label.into();
                EditCommand::DefineRecipe {
                    recipe: target.into(),
                    definition,
                }
            }
        };
        self.apply_edit(edit)
    }

    pub(super) fn set_extension_property(&mut self, id: &str, value: f32) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let contribution = self.extensions.find(id)?;
        let entity = property_entity(
            &self.session,
            &self.selected,
            self.entities.selected(),
            contribution,
        )
        .context("Select a matching marker first")?;
        let transform = EntityTransform {
            scale: [value; 3],
            ..entity.transform
        };
        self.apply_edit(EditCommand::SetEntityTransform {
            scene: self.selected.clone(),
            entity: entity.id.clone(),
            transform,
        })
    }

    pub(super) fn import_extension_asset(
        &mut self,
        id: &str,
        request: ImportRequest,
    ) -> Result<()> {
        let entry = self.extensions.find(id)?;
        ensure!(
            matches!(entry.role, ContributionRole::GlbMeshImporter),
            "This contribution is not an importer"
        );
        ensure!(
            request.kind == BrowserKind::Mesh
                && request
                    .source
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("glb")),
            "The registered importer accepts GLB meshes"
        );
        self.assets.start_registered_import(entry.id, request)
    }

    pub(super) fn extension_inspector(&mut self, ui: &mut egui::Ui) {
        let mut edit = None;
        let revision = self.session.revision();
        for entry in self.extensions.registry.active() {
            let Some(entity) = property_entity(
                &self.session,
                &self.selected,
                self.entities.selected(),
                entry,
            ) else {
                continue;
            };
            let original = entity.transform.scale;
            let make_draft = || PropertyDraft {
                scene: self.selected.clone(),
                entity: entity.id.clone(),
                revision,
                size: original[0],
            };
            let draft = self
                .extensions
                .property_drafts
                .entry(entry.id)
                .or_insert_with(make_draft);
            if draft.scene != self.selected
                || draft.entity != entity.id
                || draft.revision != revision
            {
                *draft = make_draft();
            }
            ui.add_enabled_ui(!self.session.has_active_transaction(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(entry.label);
                    ui.add(
                        egui::DragValue::new(&mut draft.size)
                            .speed(0.01)
                            .update_while_editing(false),
                    );
                    if ui
                        .add_enabled([draft.size; 3] != original, egui::Button::new("Apply"))
                        .clicked()
                    {
                        edit = Some((entry.id, draft.size));
                    }
                });
            });
        }
        if let Some((id, size)) = edit
            && let Err(error) = self.set_extension_property(id, size)
        {
            self.error = Some(format!("{error:#}"));
        }
    }

    pub(super) fn preferences_panel(&mut self, ui: &mut egui::Ui) {
        ui.add(
            egui::TextEdit::singleline(&mut self.extensions.search)
                .hint_text("Search preferences")
                .desired_width(300.0),
        );
        let query = self.extensions.search.trim().to_ascii_lowercase();
        let matches = |terms: &str| query.split_whitespace().all(|word| terms.contains(word));
        let result = egui::ScrollArea::vertical().show(ui, |ui| -> Result<()> {
            if matches("appearance editor ui font typeface nerd palette color scheme theme") {
                let current = self.extensions.current().appearance.clone();
                if let Some(appearance) = self.extensions.font_edit.show(ui, &current) {
                    self.set_editor_appearance(appearance)?;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
                ui.separator();
            }
            if matches("viewport anti-aliasing aa msaa fxaa samples") {
                let mut mode = self.anti_aliasing;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Viewport anti-aliasing");
                    for option in AntiAliasing::SPATIAL {
                        ui.selectable_value(
                            &mut mode,
                            option,
                            super::viewport::anti_aliasing_label(option),
                        );
                    }
                });
                if mode != self.anti_aliasing {
                    self.set_workspace_aa(mode)?;
                }
            }
            if matches("viewport resolution adaptive render scale") {
                use super::viewport::ResolutionMode;
                let current = self.extensions.current().viewport_resolution;
                let mut mode = current;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Viewport resolution");
                    ui.selectable_value(&mut mode, ResolutionMode::Fixed, "Fixed 960×600");
                    ui.selectable_value(&mut mode, ResolutionMode::Adaptive, "Adaptive")
                        .on_hover_text(
                            "Fit smaller docks while keeping scene and UI coordinates stable",
                        );
                });
                if mode != current {
                    self.set_workspace_viewport_resolution(mode)?;
                }
            }
            if matches("viewport construction grid axes guides") {
                let mut visible = self.extensions.current().construction_grid;
                if ui.checkbox(&mut visible, "Construction grid").changed() {
                    self.set_workspace_construction_grid(visible)?;
                }
            }
            let mut toggle = None;
            for status in self.extensions.registry.status() {
                if query
                    .split_whitespace()
                    .all(|word| "extensions".contains(word) || status.owner.contains(word))
                {
                    let mut enabled = status.requested;
                    if ui.checkbox(&mut enabled, status.owner).changed() {
                        toggle = Some((status.owner, enabled));
                    }
                    if let Some(reason) = &status.reason {
                        ui.label(reason);
                    }
                }
            }
            if let Some((owner, enabled)) = toggle {
                self.set_extension_enabled(owner, enabled)?;
            }
            if ui.button("Reset workspace preferences").clicked() {
                self.reset_workspace_preferences()?;
            }
            Ok(())
        });
        if let Err(error) = result.inner {
            self.error = Some(format!("Preferences: {error:#}"));
        }
    }

    pub(super) fn extension_panels(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for panel in self
                .extensions
                .registry
                .active()
                .filter(|entry| matches!(entry.role, ContributionRole::Panel))
            {
                ui.collapsing(panel.label, |ui| {
                    let Some((owner, _)) = panel.id.split_once('/') else {
                        return;
                    };
                    for entry in self.extensions.registry.active().filter(|entry| {
                        entry
                            .id
                            .split_once('/')
                            .is_some_and(|(namespace, _)| namespace == owner)
                    }) {
                        match entry.role {
                            ContributionRole::Action { .. } => {
                                let reason = self.extension_unavailable(entry);
                                let response = ui
                                    .add_enabled(reason.is_none(), egui::Button::new(entry.label));
                                if let Some(reason) = reason {
                                    response.on_disabled_hover_text(reason);
                                } else if response.clicked() {
                                    selected = Some(entry.id);
                                }
                            }
                            ContributionRole::GlbMeshImporter => {
                                ui.label(entry.label);
                            }
                            ContributionRole::Recipe { target, .. } => {
                                let status =
                                    if self.session.project().recipes().contains_key(target) {
                                        "in the recipe library"
                                    } else {
                                        "available to register"
                                    };
                                ui.label(format!("{} · {status}", entry.label));
                            }
                            _ => {}
                        }
                    }
                });
            }
        });
        if let Some(id) = selected
            && let Err(error) = self.invoke_action(id, None)
        {
            self.error = Some(format!("{error:#}"));
        }
    }
}

fn property_entity<'a>(
    session: &'a EditSession,
    scene: &str,
    active: Option<&str>,
    entry: &Contribution,
) -> Option<&'a Entity> {
    let ContributionRole::UniformScale { entity_prefix } = entry.role else {
        return None;
    };
    let active = active?;
    let suffix = active.strip_prefix(entity_prefix)?.strip_prefix('-')?;
    if suffix.is_empty() || !suffix.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    scene_entities(session, scene)?
        .entities
        .iter()
        .find(|entity| entity.id == active)
}
