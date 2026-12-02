use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use zeph_asset::AssetId;

use crate::{
    Entity, EntityOverride, EntityScene, EntityTransform, EntityVisual, PrefabInstance, Project,
    prefab::{RecipeProvenance, ResolvedPrefabLibrary},
    recipe::{
        RECIPE_VERSION, RecipeCatalog, RecipeDefinition, RecipeExpansion, RecipeValues,
        validate_recipe_library,
    },
};

use super::{Change, EditSession, entities, prefabs};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeMode {
    #[default]
    Linked,
    Detached,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeRequest {
    pub recipe: String,
    pub scene: String,
    pub instance: String,
    pub parent: Option<String>,
    #[serde(default)]
    pub transform: EntityTransform,
    #[serde(default)]
    pub mode: RecipeMode,
    #[serde(default, deserialize_with = "crate::recipe::deserialize_unique_map")]
    pub parameters: RecipeValues,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeRefreshRequest {
    pub scene: String,
    pub instance: String,
    #[serde(default, deserialize_with = "optional_parameters")]
    pub parameters: Option<RecipeValues>,
}

fn optional_parameters<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<RecipeValues>, D::Error> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Parameters(
        #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")] RecipeValues,
    );

    Ok(Option::<Parameters>::deserialize(deserializer)?.map(|values| values.0))
}

#[derive(Debug)]
pub struct RecipePreview {
    pub scene: EntityScene,
    pub summary: RecipePreviewSummary,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecipePreviewSummary {
    pub recipe: String,
    pub title: String,
    pub prefab: String,
    pub revision: u32,
    pub mode: RecipeMode,
    pub scene: String,
    pub instance: String,
    pub parameters: RecipeValues,
    pub assets: Vec<AssetId>,
    pub rows: Vec<RecipePreviewRow>,
    pub conflicts: Vec<RecipeConflict>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecipePreviewRow {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub source: Option<String>,
    pub transform: EntityTransform,
    pub visual: Option<EntityVisual>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecipeConflict {
    pub source: String,
    pub field: String,
}

impl EditSession {
    pub fn preview_recipe(&self, request: &RecipeRequest) -> Result<RecipePreview> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        plan_application(&self.project, request).map(|(_, preview)| preview)
    }

    pub fn preview_recipe_refresh(&self, request: &RecipeRefreshRequest) -> Result<RecipePreview> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        plan_refresh(&self.project, request).map(|(_, preview)| preview)
    }
}

pub(super) fn define(
    project: &mut Project,
    id: String,
    definition: RecipeDefinition,
) -> Result<Change> {
    if let Some(previous) = project.recipes.get(&id) {
        ensure!(
            previous == &definition || definition.revision > previous.revision,
            "changed recipe {id:?} requires a revision after {}",
            previous.revision
        );
    }
    let mut library = project.recipes.clone();
    library.insert(id, definition);
    validate_recipe_library(&library)?;
    Ok(Change::Recipes(mem::replace(&mut project.recipes, library)))
}

pub(super) fn apply(project: &mut Project, request: &RecipeRequest) -> Result<Change> {
    let (index, preview) = plan_application(project, request)?;
    entities::replace(project, index, preview.scene)
}

pub(super) fn refresh(project: &mut Project, request: &RecipeRefreshRequest) -> Result<Change> {
    let (index, preview) = plan_refresh(project, request)?;
    entities::replace(project, index, preview.scene)
}

fn plan_application(project: &Project, request: &RecipeRequest) -> Result<(usize, RecipePreview)> {
    let (index, source) = prefabs::authored(project, &request.scene)?;
    let expansion = project.expand_recipe(&request.recipe, &request.parameters)?;
    ensure!(
        !source.entities.iter().any(|row| row.id == request.instance),
        "duplicate entity ID {:?}",
        request.instance
    );
    let mut draft = source.clone();
    draft.entities.push(Entity {
        id: request.instance.clone(),
        name: expansion.title.clone(),
        parent: request.parent.clone(),
        transform: request.transform,
        visual: None,
        components: Default::default(),
    });
    let mut instance = PrefabInstance::new(request.instance.clone(), expansion.prefab.clone());
    instance.overrides.clone_from(&expansion.overrides);
    instance.recipe = Some(provenance(
        &request.recipe,
        &expansion,
        expansion.overrides.clone(),
    ));
    draft.prefab_instances.push(instance);
    draft.resolve_prefabs(&project.prefabs)?;
    draft.resolve_behavior_graphs(project.behavior_graphs())?;
    draft.validate()?;
    project.validate_entity_assets(index, &draft)?;
    let rows = preview_rows(&draft, &request.instance);
    if request.mode == RecipeMode::Detached {
        draft.detach_prefab(&request.instance)?;
    }
    Ok((
        index,
        RecipePreview {
            scene: draft,
            summary: RecipePreviewSummary {
                recipe: request.recipe.clone(),
                title: expansion.title,
                prefab: expansion.prefab,
                revision: expansion.revision,
                mode: request.mode,
                scene: request.scene.clone(),
                instance: request.instance.clone(),
                parameters: expansion.parameters,
                assets: expansion.assets,
                rows,
                conflicts: Vec::new(),
            },
        },
    ))
}

fn plan_refresh(
    project: &Project,
    request: &RecipeRefreshRequest,
) -> Result<(usize, RecipePreview)> {
    let (index, source) = prefabs::authored(project, &request.scene)?;
    let mut draft = source.clone();
    let instance = draft
        .prefab_instances
        .iter_mut()
        .find(|instance| instance.anchor == request.instance)
        .with_context(|| format!("unknown linked prefab instance {:?}", request.instance))?;
    let resolved = ResolvedPrefabLibrary::new(&project.prefabs)?;
    let (expansion, conflicts) = refresh_instance(
        &project.recipe_catalog(&resolved),
        instance,
        request.parameters.as_ref(),
    )?;
    let recipe = instance
        .recipe
        .as_ref()
        .expect("refreshed instance")
        .recipe
        .clone();
    draft.resolve_prefabs_with(&resolved)?;
    draft.resolve_behavior_graphs(project.behavior_graphs())?;
    draft.validate()?;
    project.validate_entity_assets(index, &draft)?;
    let rows = preview_rows(&draft, &request.instance);
    Ok((
        index,
        RecipePreview {
            scene: draft,
            summary: RecipePreviewSummary {
                recipe,
                title: expansion.title,
                prefab: expansion.prefab,
                revision: expansion.revision,
                mode: RecipeMode::Linked,
                scene: request.scene.clone(),
                instance: request.instance.clone(),
                parameters: expansion.parameters,
                assets: expansion.assets,
                rows,
                conflicts,
            },
        },
    ))
}

pub(super) fn refresh_instance(
    catalog: &RecipeCatalog<'_>,
    instance: &mut PrefabInstance,
    parameters: Option<&RecipeValues>,
) -> Result<(RecipeExpansion, Vec<RecipeConflict>)> {
    let previous = instance
        .recipe
        .as_ref()
        .with_context(|| format!("instance {:?} has no recipe provenance", instance.anchor))?;
    let parameters = parameters.unwrap_or(&previous.parameters);
    let expansion = catalog.expand(&previous.recipe, parameters)?;
    ensure!(
        expansion.prefab == instance.prefab,
        "recipe {:?} changed prefab from {:?} to {:?} at instance {:?}",
        previous.recipe,
        instance.prefab,
        expansion.prefab,
        instance.anchor
    );
    ensure!(
        expansion.revision >= previous.revision,
        "recipe {:?} revision {} precedes installed revision {}",
        previous.recipe,
        expansion.revision,
        previous.revision
    );
    let recipe = previous.recipe.clone();
    let mut conflicts = Vec::new();
    let generated = merge_overrides(
        &mut instance.overrides,
        &previous.generated,
        &expansion.overrides,
        &mut conflicts,
    );
    instance.recipe = Some(provenance(&recipe, &expansion, generated));
    Ok((expansion, conflicts))
}

fn provenance(
    recipe: &str,
    expansion: &RecipeExpansion,
    generated: BTreeMap<String, EntityOverride>,
) -> RecipeProvenance {
    RecipeProvenance {
        recipe: recipe.to_owned(),
        version: RECIPE_VERSION,
        revision: expansion.revision,
        parameters: expansion.parameters.clone(),
        generated,
    }
}

fn preview_rows(scene: &EntityScene, anchor: &str) -> Vec<RecipePreviewRow> {
    scene
        .entities
        .iter()
        .filter_map(|row| {
            let source = if row.id == anchor {
                None
            } else {
                let member = scene
                    .prefab_member(&row.id)
                    .filter(|member| member.anchor == anchor)?;
                Some(member.source.clone())
            };
            Some(RecipePreviewRow {
                id: row.id.clone(),
                name: row.name.clone(),
                parent: row.parent.clone(),
                source,
                transform: row.transform,
                visual: row.visual.clone(),
            })
        })
        .collect()
}

fn merge_overrides(
    current: &mut BTreeMap<String, EntityOverride>,
    previous: &BTreeMap<String, EntityOverride>,
    next: &BTreeMap<String, EntityOverride>,
    conflicts: &mut Vec<RecipeConflict>,
) -> BTreeMap<String, EntityOverride> {
    let mut generated = BTreeMap::new();
    let paths: BTreeSet<_> = previous.keys().chain(next.keys()).collect();
    let empty = EntityOverride::default();
    for path in paths {
        let current_patch = current.entry(path.clone()).or_default();
        let previous = previous.get(path).unwrap_or(&empty);
        let next = next.get(path).unwrap_or(&empty);
        let mut merge = Merge {
            source: path,
            conflicts,
        };
        let mut owned = EntityOverride {
            name: merge.field(
                &mut current_patch.name,
                &previous.name,
                &next.name,
                "name",
                PartialEq::eq,
            ),
            visual: merge.field(
                &mut current_patch.visual,
                &previous.visual,
                &next.visual,
                "visual",
                PartialEq::eq,
            ),
            ..Default::default()
        };
        owned.transform.translation = merge.axes(
            &mut current_patch.transform.translation,
            &previous.transform.translation,
            &next.transform.translation,
            ["translation.x", "translation.y", "translation.z"],
        );
        owned.transform.rotation_degrees = merge.axes(
            &mut current_patch.transform.rotation_degrees,
            &previous.transform.rotation_degrees,
            &next.transform.rotation_degrees,
            [
                "rotation_degrees.x",
                "rotation_degrees.y",
                "rotation_degrees.z",
            ],
        );
        owned.transform.scale = merge.axes(
            &mut current_patch.transform.scale,
            &previous.transform.scale,
            &next.transform.scale,
            ["scale.x", "scale.y", "scale.z"],
        );
        if current_patch.is_empty() {
            current.remove(path);
        }
        if !owned.is_empty() {
            generated.insert(path.clone(), owned);
        }
    }
    generated
}

struct Merge<'a> {
    source: &'a str,
    conflicts: &'a mut Vec<RecipeConflict>,
}

impl Merge<'_> {
    fn axes(
        &mut self,
        current: &mut [Option<f32>; 3],
        previous: &[Option<f32>; 3],
        next: &[Option<f32>; 3],
        fields: [&str; 3],
    ) -> [Option<f32>; 3] {
        std::array::from_fn(|axis| {
            self.field(
                &mut current[axis],
                &previous[axis],
                &next[axis],
                fields[axis],
                |a, b| a.map(f32::to_bits) == b.map(f32::to_bits),
            )
        })
    }

    fn field<T: Clone>(
        &mut self,
        current: &mut Option<T>,
        previous: &Option<T>,
        next: &Option<T>,
        field: &str,
        equal: impl Fn(&Option<T>, &Option<T>) -> bool,
    ) -> Option<T> {
        if equal(current, previous) {
            current.clone_from(next);
            return next.clone();
        }
        if (previous.is_some() || next.is_some()) && !equal(current, next) {
            self.conflicts.push(RecipeConflict {
                source: self.source.to_owned(),
                field: field.to_owned(),
            });
        }
        // Keep ownership at the last value applied, even when a manual edit now matches the recipe.
        next.as_ref().and(previous.clone())
    }
}
