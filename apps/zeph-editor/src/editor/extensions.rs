use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_editor::extensions::{
    API_VERSION, ActionOperation, Capability, Contribution, ContributionRole, Descriptor, PanelId,
    Registry, package::EditorTool,
};
use zeph_render::{
    Entity, EntityTransform, EntityVisual,
    components::ComponentSet,
    editing::{EditCommand, EditSession},
};
use zeph_rhi::AntiAliasing;

use super::{
    Editor,
    appearance::{FontEdit, Settings as AppearanceSettings},
    assets::{BrowserKind, ImportRequest},
    layout::Panel,
    preferences::{Preferences, Values},
    scene_entities,
};

mod offset_tools;
mod packages;
mod panels;
mod preferences_panel;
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
            role: ContributionRole::Panel {
                draw: panels::marker_tools,
            },
        },
        Contribution {
            id: "showcase-tools/scene-summary",
            label: "Scene Summary",
            role: ContributionRole::DockPanel {
                draw: panels::scene_summary,
            },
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
    packages: packages::Packages,
    search: String,
    preferences_category: preferences_panel::Category,
    font_edit: FontEdit,
    property_drafts: BTreeMap<&'static str, PropertyDraft>,
    sync_panels: bool,
    panel_focus: Option<(PanelId, Panel)>,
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
        let mut packages = packages::Packages::load(root);
        packages.refresh(&registry, &preferences.current().enabled_extensions);
        (
            Self {
                preferences,
                registry,
                packages,
                search: String::new(),
                preferences_category: preferences_panel::Category::default(),
                font_edit: FontEdit::default(),
                property_drafts: BTreeMap::new(),
                sync_panels: false,
                panel_focus: None,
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

    pub(super) fn take_panel_focus(&mut self) -> Option<Panel> {
        let (source, target) = self.panel_focus.take()?;
        self.packages.dock(source).map(|_| target)
    }

    pub fn current(&self) -> &Values {
        self.preferences.current()
    }

    pub(super) fn edit_export_presets(&mut self, edit: super::exporter::PresetEdit) -> Result<()> {
        let mut values = self.preferences.current().clone();
        edit.apply(&mut values.export_presets)?;
        self.preferences.apply(values)
    }

    pub fn inspect(&self) -> Value {
        let mut extensions: Vec<_> = self
            .registry
            .status()
            .iter()
            .map(|status| json!(status))
            .collect();
        extensions.extend(self.packages.inspect(&self.current().enabled_extensions));
        let mut active_contributions: Vec<_> =
            self.registry.active().map(|entry| json!(entry)).collect();
        for package in self.packages.active() {
            active_contributions.extend([
                json!({"id":package.editor.dock,"label":package.editor.dock_label,"role":{"kind":"dock_panel"}}),
                json!({"id":package.editor.command,"label":package.editor.command_label,"role":{"kind":"action"}}),
            ]);
        }
        json!({
            "api": API_VERSION,
            "extensions": extensions,
            "active_contributions": active_contributions,
            "package_problems": self.packages.problems,
        })
    }

    pub fn has_shared_panels(&self) -> bool {
        self.registry
            .active()
            .any(|entry| matches!(entry.role, ContributionRole::Panel { .. }))
    }

    pub fn dock_panels(&self) -> impl Iterator<Item = (PanelId, &str)> + '_ {
        self.registry
            .active()
            .filter(|entry| matches!(entry.role, ContributionRole::DockPanel { .. }))
            .map(|entry| {
                (
                    PanelId::new(entry.id).expect("validated dock panel ID"),
                    entry.label,
                )
            })
            .chain(
                self.packages
                    .active()
                    .map(|package| (package.editor.dock, package.editor.dock_label.as_str())),
            )
    }

    fn dock_panel(&self, panel: PanelId) -> Option<&'static Contribution> {
        self.registry
            .find(panel.as_str())
            .filter(|entry| matches!(entry.role, ContributionRole::DockPanel { .. }))
    }

    pub fn dock_label(&self, id: PanelId) -> Option<&str> {
        self.dock_panel(id).map(|panel| panel.label).or_else(|| {
            self.packages
                .dock(id)
                .map(|package| package.editor.dock_label.as_str())
        })
    }

    fn refresh_packages(&mut self) {
        self.packages.refresh(
            &self.registry,
            &self.preferences.current().enabled_extensions,
        );
        self.sync_panels = true;
    }

    pub fn take_panel_sync(&mut self) -> bool {
        std::mem::take(&mut self.sync_panels)
    }

    fn actions(&self) -> impl Iterator<Item = &'static Contribution> + '_ {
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

    pub(super) fn set_workspace_preview_options(
        &mut self,
        lightweight: bool,
        fast_indexed_drag: bool,
        show_asset_drop_preview: bool,
    ) -> Result<()> {
        ensure!(
            !self.has_gesture(),
            "Finish or cancel the pointer gesture first"
        );
        let mut candidate = self.extensions.current().clone();
        let changed = candidate.lightweight_preview != lightweight;
        candidate.lightweight_preview = lightweight;
        candidate.fast_indexed_drag = Some(fast_indexed_drag);
        candidate.hide_asset_drop_preview = !show_asset_drop_preview;
        self.extensions.preferences.apply(candidate)?;
        self.preview_pending |= changed;
        Ok(())
    }

    pub(super) fn set_editor_appearance(&mut self, appearance: AppearanceSettings) -> Result<()> {
        let mut candidate = self.extensions.current().clone();
        if candidate.appearance.active_custom_font() != appearance.active_custom_font() {
            appearance.validate_font()?;
        }
        candidate.appearance = appearance;
        self.extensions.preferences.apply(candidate)
    }

    pub(super) fn set_extension_enabled(&mut self, owner: &str, enabled: bool) -> Result<()> {
        if self.extensions.packages.contains(owner) {
            if enabled {
                self.extensions
                    .packages
                    .can_enable(owner, &self.extensions.registry)?;
            }
            let mut candidate = self.extensions.current().clone();
            candidate.enabled_extensions.insert(owner.into(), enabled);
            self.extensions.preferences.apply(candidate)?;
            self.extensions.refresh_packages();
            return Ok(());
        }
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
        candidate.construction_grid = Values::default().construction_grid;
        candidate.lightweight_preview = false;
        candidate.fast_indexed_drag = None;
        candidate.hide_asset_drop_preview = false;
        candidate.hide_asset_thumbnails = false;
        candidate.console_timestamps = Default::default();
        candidate.search_double_shift = false;
        candidate.script_diagnostic_delay_ms =
            super::preferences::DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS;
        candidate.rust_incremental = false;
        candidate.script_bracket_colors = true;
        candidate.appearance = Default::default();
        for descriptor in DESCRIPTORS {
            candidate.enabled_extensions.remove(descriptor.owner);
        }
        for owner in self.extensions.packages.owners() {
            candidate.enabled_extensions.remove(owner);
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
        self.extensions.refresh_packages();
    }

    pub(super) fn extension_actions(
        &self,
    ) -> impl Iterator<Item = (&str, &str, Option<&'static str>)> {
        self.extensions
            .actions()
            .map(|entry| (entry.id, entry.label, self.extension_unavailable(entry)))
            .chain(self.extensions.packages.active().map(|package| {
                (
                    package.editor.command.as_str(),
                    package.editor.command_label.as_str(),
                    self.package_action_unavailable(package.editor.tool),
                )
            }))
    }

    fn package_action_unavailable(&self, tool: EditorTool) -> Option<&'static str> {
        match tool {
            EditorTool::SceneTools => self.create_cube_unavailable(),
            EditorTool::AssetReview => self
                .assets
                .is_busy()
                .then_some("An asset job is already running"),
        }
    }

    fn create_cube_unavailable(&self) -> Option<&'static str> {
        if self.play.active() || self.session.has_active_transaction() {
            Some("Return to an idle edit session first")
        } else {
            scene_entities(&self.session, &self.selected)
                .is_none()
                .then_some("Open a scene with editable entities")
        }
    }

    pub(super) fn extension_unavailable(&self, entry: &Contribution) -> Option<&'static str> {
        if self.play.active() || self.session.has_active_transaction() {
            return Some("Return to an idle edit session first");
        }
        match entry.role {
            ContributionRole::Action {
                operation: ActionOperation::CreateCube { .. },
            } => self.create_cube_unavailable(),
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
        if let Some(package) = self.extensions.packages.action(id).cloned() {
            if let Some(reason) = self.package_action_unavailable(package.editor.tool) {
                anyhow::bail!("{reason}");
            }
            if package.editor.tool == EditorTool::AssetReview {
                self.assets.scan_asset_review_sources()?;
                let dock = package.editor.dock;
                self.extensions.panel_focus = Some((dock, Panel::Plugin(dock)));
                return Ok(());
            }
            let components = Self::package_components(&package)?;
            let name = package
                .editor
                .entity_name
                .as_deref()
                .context("Missing package entity name")?;
            let edit = self.create_cube_edit(&package.owner, name, components)?;
            if package.runtime.is_some() {
                self.session.begin_transaction()?;
                let preview = self.session.preview_transaction([edit.clone()]);
                self.session.cancel_transaction()?;
                preview?;
                self.publish_package_behavior(&package)?;
            }
            return self.apply_edit(edit);
        }
        let entry = self.extensions.find(id)?;
        if let Some(reason) = self.extension_unavailable(entry) {
            anyhow::bail!("{reason}");
        }
        let ContributionRole::Action { operation } = entry.role else {
            unreachable!("validated extension action");
        };
        let edit = match operation {
            ActionOperation::CreateCube { id_prefix, name } => {
                self.create_cube_edit(id_prefix, name, ComponentSet::default())?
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

    fn create_cube_edit(
        &self,
        id_prefix: &str,
        name: &str,
        components: ComponentSet,
    ) -> Result<EditCommand> {
        let scene =
            scene_entities(&self.session, &self.selected).context("No editable entity scene")?;
        let id = (1..=scene.entities.len() + 1)
            .map(|index| format!("{id_prefix}-{index}"))
            .find(|id| scene.entities.iter().all(|entity| entity.id != *id))
            .context("No unused marker ID")?;
        Ok(EditCommand::CreateEntity {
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
                components,
            },
        })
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
            if !self
                .entities
                .matches_property(&[entry.label, entry.id, "extension"])
            {
                continue;
            }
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
