use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::editing::{
    EditCommand, RecipeMode, RecipePreview, RecipeRefreshRequest, RecipeRequest,
};
use zeph_render::{
    EntityScene, EntityTransform, RecipeDefinition, RecipeInspection, RecipeParameter, RecipeValue,
    RecipeValues,
};

use super::{Editor, PreviewRestart, scene_entities};

pub(super) const APPLY_RECIPE: &str = "apply_recipe";
pub(super) const REFRESH_RECIPE: &str = "refresh_recipe";
pub(super) const DEFINE_RECIPE: &str = "define_recipe";

#[derive(Default)]
pub(super) struct Recipes {
    form: Form,
    prepared: Option<Prepared>,
}

struct Form {
    recipe: Option<String>,
    parameters: RecipeValues,
    instance: String,
    parent_to_selection: bool,
    transform: EntityTransform,
    mode: RecipeMode,
    refresh: Option<String>,
    dependencies: Option<(u64, RecipeInspection)>,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            recipe: None,
            parameters: RecipeValues::new(),
            instance: String::new(),
            parent_to_selection: false,
            transform: EntityTransform::default(),
            mode: RecipeMode::Linked,
            refresh: None,
            dependencies: None,
        }
    }
}

struct Prepared {
    request: Request,
    revision: u64,
    preview: RecipePreview,
}

enum Request {
    Apply(RecipeRequest),
    Refresh(RecipeRefreshRequest),
}

impl Request {
    fn scene(&self) -> &str {
        match self {
            Self::Apply(request) => &request.scene,
            Self::Refresh(request) => &request.scene,
        }
    }
}

impl Recipes {
    pub fn preview_scene(&self, scene: &str, revision: u64) -> Option<&EntityScene> {
        self.prepared
            .as_ref()
            .filter(|prepared| prepared.revision == revision && prepared.request.scene() == scene)
            .map(|prepared| &prepared.preview.scene)
    }

    pub fn leave_scene(&mut self) {
        self.form.refresh = None;
    }
}

impl Editor {
    pub(super) fn inspect_recipes(&self, recipe: Option<&str>) -> Result<Value> {
        let project = self.session.project();
        let details = recipe
            .map(|id| {
                let definition = project
                    .recipes()
                    .get(id)
                    .with_context(|| format!("Unknown recipe {id:?}"))?;
                Ok::<_, anyhow::Error>(
                    json!({"definition": definition, "dependencies": project.inspect_recipe(id)?}),
                )
            })
            .transpose()?;
        Ok(json!({
            "library": project.recipes().keys().collect::<Vec<_>>(),
            "selected": self.recipes.form.recipe,
            "recipe": details,
        }))
    }

    pub(super) fn preview_recipe(&mut self, request: RecipeRequest) -> Result<Value> {
        self.prepare_recipe(Request::Apply(request))
    }

    pub(super) fn preview_recipe_refresh(
        &mut self,
        request: RecipeRefreshRequest,
    ) -> Result<Value> {
        self.prepare_recipe(Request::Refresh(request))
    }

    fn prepare_recipe(&mut self, request: Request) -> Result<Value> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let preview = match &request {
            Request::Apply(request) => self.session.preview_recipe(request)?,
            Request::Refresh(request) => self.session.preview_recipe_refresh(request)?,
        };
        let result = serde_json::to_value(&preview.summary)?;
        self.terrain_tools.enabled = false;
        self.recipes.prepared = Some(Prepared {
            request,
            revision: self.session.revision(),
            preview,
        });
        self.restart_recipe_preview();
        self.status = "Recipe preview ready".into();
        self.error = None;
        Ok(result)
    }

    pub(super) fn showing_recipe_preview(&self) -> bool {
        !self.play.active()
            && self
                .recipes
                .preview_scene(&self.selected, self.session.revision())
                .is_some()
    }

    pub(super) fn inspect_recipe_preview(&self) -> Value {
        let Some(prepared) = &self.recipes.prepared else {
            return Value::Null;
        };
        json!({
            "revision": prepared.revision,
            "visible": self.showing_recipe_preview(),
            "preview": prepared.preview.summary,
        })
    }

    pub(super) fn apply_recipe_preview(&mut self) -> Result<()> {
        self.ensure_editing()?;
        let prepared = self
            .recipes
            .prepared
            .as_ref()
            .context("Preview a recipe first")?;
        ensure!(
            prepared.revision == self.session.revision(),
            "The project changed. Preview the recipe again"
        );
        let (action, command) = match &prepared.request {
            Request::Apply(request) => (
                APPLY_RECIPE,
                EditCommand::ApplyRecipe {
                    request: request.clone(),
                },
            ),
            Request::Refresh(request) => (
                REFRESH_RECIPE,
                EditCommand::RefreshRecipe {
                    request: request.clone(),
                },
            ),
        };
        self.invoke_action(action, Some(command))?;
        self.clear_recipe_preview();
        Ok(())
    }

    pub(super) fn clear_recipe_preview(&mut self) -> bool {
        let cleared = self.recipes.prepared.take().is_some();
        if cleared {
            self.restart_recipe_preview();
        }
        cleared
    }

    fn restart_recipe_preview(&mut self) {
        self.restart_preview
            .get_or_insert(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }

    pub(super) fn recipe_arguments(&self, action: &str) -> Option<Value> {
        let form = &self.recipes.form;
        let project = self.session.project();
        match action {
            APPLY_RECIPE => {
                let scene = scene_entities(&self.session, &self.selected)?;
                let (id, _) = form
                    .recipe
                    .as_ref()
                    .and_then(|id| project.recipes().get_key_value(id))
                    .or_else(|| project.recipes().first_key_value())?;
                Some(
                    json!({"request": form.request(id, scene, &self.selected, self.entities.selected())}),
                )
            }
            REFRESH_RECIPE => {
                let (anchor, _) = self.selected_recipe_instance()?;
                Some(json!({"request": {"scene": self.selected, "instance": anchor}}))
            }
            DEFINE_RECIPE => {
                let (id, definition) = form
                    .recipe
                    .as_ref()
                    .and_then(|id| project.recipes().get_key_value(id))
                    .or_else(|| project.recipes().first_key_value())?;
                Some(json!({"recipe": id, "definition": definition}))
            }
            _ => None,
        }
    }

    pub(super) fn selected_recipe_instance(
        &self,
    ) -> Option<(&str, &zeph_render::RecipeProvenance)> {
        let scene = scene_entities(&self.session, &self.selected)?;
        let active = self.entities.selected()?;
        let anchor = scene
            .prefab_member(active)
            .map_or(active, |member| member.anchor.as_str());
        let row = scene
            .prefab_instances
            .iter()
            .find(|instance| instance.anchor == anchor)?;
        Some((anchor, row.recipe.as_ref()?))
    }

    pub(super) fn recipe_browser(&mut self, ui: &mut egui::Ui, editable: bool) {
        if self.session.project().recipes().is_empty() {
            return;
        }
        ui.separator();
        ui.heading("Recipes");
        self.tool_action(ui, DEFINE_RECIPE, Some("Edit recipe definition"));
        let result = ui.add_enabled_ui(editable, |ui| self.recipe_form(ui)).inner;
        if let Err(error) = result {
            self.error = Some(format!("Recipe: {error:#}"));
        }
    }

    fn recipe_form(&mut self, ui: &mut egui::Ui) -> Result<()> {
        let project = self.session.project();
        let selected = self
            .selected_recipe_instance()
            .filter(|(_, recipe)| project.recipes().contains_key(&recipe.recipe))
            .filter(|_| ui.button("Refresh selected recipe").clicked())
            .map(|(anchor, recipe)| {
                (
                    anchor.to_owned(),
                    recipe.recipe.clone(),
                    recipe.parameters.clone(),
                )
            });
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            ui.label("Open an editable scene to place a recipe.");
            return Ok(());
        };
        let form = &mut self.recipes.form;
        let mut changed = false;
        if let Some((anchor, recipe, parameters)) = selected {
            form.recipe = Some(recipe);
            form.refresh = Some(anchor);
            form.parameters = parameters;
            changed = true;
        }
        if let Some(anchor) = &form.refresh {
            ui.label(format!("Refresh {anchor}"));
            if ui.button("New placement").clicked() {
                form.refresh = None;
                changed = true;
            }
        }
        if form.refresh.is_none() {
            let previous = form.recipe.clone();
            egui::ComboBox::from_id_salt("recipe")
                .selected_text(
                    form.recipe
                        .as_ref()
                        .and_then(|id| project.recipes().get(id))
                        .map_or("Select recipe", |definition| &definition.title),
                )
                .show_ui(ui, |ui| {
                    for (id, definition) in project.recipes() {
                        ui.selectable_value(&mut form.recipe, Some(id.clone()), &definition.title);
                    }
                });
            if previous != form.recipe {
                form.parameters.clear();
                changed = true;
            }
        }
        let Some((id, definition)) = form
            .recipe
            .as_ref()
            .and_then(|id| project.recipes().get_key_value(id))
        else {
            if changed {
                self.clear_recipe_preview();
            }
            return Ok(());
        };
        let revision = self.session.revision();
        if ui.button("Inspect dependencies").clicked() {
            form.dependencies = Some((revision, project.inspect_recipe(id)?));
        }
        if let Some((checked, details)) = &form.dependencies
            && *checked == revision
            && details.recipe == *id
        {
            draw_dependencies(ui, details);
        }
        changed |= draw_parameters(ui, definition, &mut form.parameters);
        if form.refresh.is_none() {
            changed |= form.placement(ui, scene, self.entities.selected().is_some());
        }
        let request = ui.button("Preview recipe").clicked().then(|| {
            form.refresh.as_ref().map_or_else(
                || {
                    Request::Apply(form.request(
                        id,
                        scene,
                        &self.selected,
                        self.entities.selected(),
                    ))
                },
                |anchor| {
                    Request::Refresh(RecipeRefreshRequest {
                        scene: self.selected.clone(),
                        instance: anchor.clone(),
                        parameters: Some(form.parameters.clone()),
                    })
                },
            )
        });
        if changed {
            self.clear_recipe_preview();
        }
        if let Some(request) = request {
            self.prepare_recipe(request)?;
        }
        let mut apply = false;
        let mut clear = false;
        if let Some(prepared) = &self.recipes.prepared {
            let summary = &prepared.preview.summary;
            ui.label(format!(
                "{}, {} entities",
                summary.title,
                summary.rows.len()
            ));
            egui::CollapsingHeader::new("Preview entities").show(ui, |ui| {
                for row in &summary.rows {
                    ui.label(&row.name).on_hover_text(&row.id);
                }
            });
            if !summary.conflicts.is_empty() {
                ui.label("Local edits retained");
                for conflict in &summary.conflicts {
                    ui.label(format!("{}, {}", conflict.source, conflict.field));
                }
            }
            ui.horizontal_wrapped(|ui| {
                apply = ui.button("Apply preview").clicked();
                clear = ui.button("Cancel preview").clicked();
            });
        }
        if apply {
            self.apply_recipe_preview()?;
        } else if clear {
            self.clear_recipe_preview();
        }
        Ok(())
    }
}

impl Form {
    fn request(
        &self,
        recipe: &str,
        scene: &EntityScene,
        scene_id: &str,
        selected: Option<&str>,
    ) -> RecipeRequest {
        RecipeRequest {
            recipe: recipe.into(),
            scene: scene_id.into(),
            instance: if self.instance.trim().is_empty() {
                available_instance(scene)
            } else {
                self.instance.trim().to_owned()
            },
            parent: selected
                .filter(|_| self.parent_to_selection)
                .map(str::to_owned),
            transform: self.transform,
            mode: self.mode,
            parameters: self.parameters.clone(),
        }
    }

    fn placement(&mut self, ui: &mut egui::Ui, scene: &EntityScene, has_selection: bool) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .selectable_value(&mut self.mode, RecipeMode::Linked, "Linked")
                .changed();
            changed |= ui
                .selectable_value(&mut self.mode, RecipeMode::Detached, "Editable entities")
                .changed();
        });
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut self.instance)
                    .hint_text(available_instance(scene))
                    .char_limit(64),
            )
            .changed();
        changed |= ui
            .add_enabled(
                has_selection,
                egui::Checkbox::new(&mut self.parent_to_selection, "Parent to selection"),
            )
            .changed();
        ui.horizontal_wrapped(|ui| {
            for (axis, coordinate) in ["X", "Y", "Z"]
                .into_iter()
                .zip(&mut self.transform.translation)
            {
                changed |=
                    super::theme::axis_drag(ui, axis, egui::DragValue::new(coordinate).speed(0.05))
                        .changed();
            }
        });
        changed
    }
}

fn available_instance(scene: &EntityScene) -> String {
    (1..=scene.entities.len() + 1)
        .map(|index| format!("recipe-{index}"))
        .find(|id| scene.entities.iter().all(|entity| &entity.id != id))
        .expect("one free recipe anchor ID")
}

fn draw_parameters(
    ui: &mut egui::Ui,
    definition: &RecipeDefinition,
    values: &mut RecipeValues,
) -> bool {
    let mut changed = false;
    values.retain(|name, _| definition.parameters.contains_key(name));
    for (name, spec) in &definition.parameters {
        let value = values
            .entry(name.clone())
            .or_insert_with(|| spec.default_value());
        if !matches!(
            (spec, &*value),
            (RecipeParameter::Number { .. }, RecipeValue::Number(_))
                | (RecipeParameter::Text { .. }, RecipeValue::Text(_))
        ) {
            *value = spec.default_value();
        }
        ui.label(name.replace('_', " "));
        match (spec, value) {
            (RecipeParameter::Number { min, max, .. }, RecipeValue::Number(value)) => {
                changed |= ui
                    .add(egui::DragValue::new(value).speed(0.02).range(*min..=*max))
                    .changed();
            }
            (RecipeParameter::Text { .. }, RecipeValue::Text(value)) => {
                changed |= ui
                    .add(egui::TextEdit::singleline(value).char_limit(128))
                    .changed();
            }
            _ => unreachable!("value type was reset to match the parameter"),
        }
    }
    changed
}

fn draw_dependencies(ui: &mut egui::Ui, details: &RecipeInspection) {
    ui.label(format!("Prefab, {}", details.prefab));
    for module in &details.requires {
        let missing = details.missing_modules.contains(module);
        ui.label(if missing {
            format!("Missing module, {module}")
        } else {
            module.clone()
        });
    }
    for asset in &details.assets {
        let missing = details.missing_assets.contains(asset);
        ui.label(if missing {
            format!("Missing asset, {asset}")
        } else {
            asset.to_string()
        });
    }
    for prefab in &details.missing_prefabs {
        ui.label(format!("Missing prefab, {prefab}"));
    }
    for member in &details.missing_members {
        ui.label(format!("Missing prefab member, {member}"));
    }
}
