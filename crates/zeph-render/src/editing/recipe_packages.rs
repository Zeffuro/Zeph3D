use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::{
    Entity, EntityScene, EntityVisual, MAX_RECIPE_PACKAGES, PackagePlan, PrefabInstance,
    PrefabLibrary, Project, RecipeLibrary, RecipePackage, RecipePackagePins, RecipeValues,
    prefab::ResolvedPrefabLibrary,
    project_meshes::PendingEntityAssets,
    recipe::{RecipeCatalog, validate_recipe_library},
    recipe_package::{fingerprint, validate_pins},
};

use super::{Change, EditSession, changes::entity_scene_mut, recipes};

#[derive(Debug)]
pub(super) struct PackageChange {
    pins: RecipePackagePins,
    prefabs: PrefabLibrary,
    recipes: RecipeLibrary,
    scenes: Vec<(usize, EntityScene)>,
}

impl PackageChange {
    pub(super) fn saved_entities(&self, index: usize) -> Option<&EntityScene> {
        self.scenes
            .iter()
            .find(|(scene, _)| *scene == index)
            .map(|(_, scene)| scene)
    }

    pub(super) fn swap(&mut self, project: &mut Project) {
        mem::swap(&mut self.pins, &mut project.recipe_packages);
        mem::swap(&mut self.prefabs, &mut project.prefabs);
        mem::swap(&mut self.recipes, &mut project.recipes);
        for (index, scene) in &mut self.scenes {
            mem::swap(entity_scene_mut(project, *index), scene);
        }
    }

    pub(super) fn differs(&self, project: &Project) -> bool {
        self.pins != project.recipe_packages
    }
}

impl EditSession {
    pub fn preview_recipe_package(&self, package: &RecipePackage) -> Result<PackagePlan> {
        self.preview_recipe_packages(std::slice::from_ref(package))
            .map(|mut plans| plans.remove(0))
    }

    pub fn preview_recipe_packages(&self, packages: &[RecipePackage]) -> Result<Vec<PackagePlan>> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        plan(&self.project, packages).map(|(plans, _, _)| plans)
    }
}

pub(super) fn install(project: &mut Project, packages: &[RecipePackage]) -> Result<Change> {
    let (_, mut change, pending) = plan(project, packages)?;
    pending.register(project);
    change.swap(project);
    Ok(Change::RecipePackages(Box::new(change)))
}

fn plan(
    project: &Project,
    packages: &[RecipePackage],
) -> Result<(Vec<PackagePlan>, PackageChange, PendingEntityAssets)> {
    ensure!(
        (1..=MAX_RECIPE_PACKAGES).contains(&packages.len()),
        "select between 1 and {MAX_RECIPE_PACKAGES} recipe packages"
    );
    let mut ordered = BTreeMap::new();
    for package in packages {
        ensure!(
            ordered.insert(package.id.as_str(), package).is_none(),
            "duplicate recipe package {:?}",
            package.id
        );
    }
    let mut change = PackageChange {
        pins: project.recipe_packages.clone(),
        prefabs: project.prefabs.clone(),
        recipes: project.recipes.clone(),
        scenes: Vec::new(),
    };
    let mut summaries = Vec::with_capacity(packages.len());
    let mut recipe_owners = BTreeMap::new();
    for package in ordered.values().copied() {
        let summary = stage_package(project, package, &mut change)?;
        for id in package.recipes.keys() {
            recipe_owners.insert(id.as_str(), summaries.len());
        }
        summaries.push(summary);
    }

    validate_pins(&change.pins, &change.prefabs, &change.recipes)?;
    validate_recipe_library(&change.recipes)?;
    let resolved = ResolvedPrefabLibrary::new(&change.prefabs)?;
    project.validate_prefab_materials(&change.prefabs)?;
    let catalog = RecipeCatalog {
        recipes: &change.recipes,
        prefabs: &change.prefabs,
        mesh_ids: &project.manifest_mesh_ids,
        animation_ids: &project.manifest_animation_ids,
        resolved: &resolved,
    };
    for package in ordered.values().copied() {
        validate_bindings(project, package, &change.pins, &catalog, &resolved)?;
    }
    if &project.prefabs != catalog.prefabs {
        for id in project
            .recipes
            .keys()
            .filter(|id| !recipe_owners.contains_key(id.as_str()))
        {
            ensure!(
                catalog.inspect(id)?.usable || !project.inspect_recipe(id)?.usable,
                "package upgrade makes existing recipe {id:?} unavailable"
            );
        }
    }
    let mut pending = PendingEntityAssets::default();
    let entities = || change.prefabs.values().flat_map(|prefab| &prefab.entities);
    pending.prepare_decals(project, entities().flat_map(Entity::decal_textures))?;
    pending.prepare_skins(project, entities().filter_map(Entity::skin_id))?;
    pending.prepare_sprites(project, entities().flat_map(Entity::sprite_texture_ids))?;
    project.validate_prefab_skins(&change.prefabs, &pending)?;
    project.validate_prefab_sprite_animations(&change.prefabs, &pending)?;
    pending.validate_textures(project, None)?;
    if summaries.iter().any(|summary| summary.changed) {
        change.scenes = refresh_scenes(
            project,
            &recipe_owners,
            &catalog,
            &resolved,
            &pending,
            &mut summaries,
        )?;
    }
    Ok((summaries, change, pending))
}

fn stage_package(
    project: &Project,
    package: &RecipePackage,
    change: &mut PackageChange,
) -> Result<PackagePlan> {
    let pin = package.pin()?;
    let previous = project.recipe_packages.get(&package.id);
    if let Some(previous) = previous {
        ensure!(
            package.version >= previous.version,
            "package downgrade from {} to {} is unsupported",
            previous.version,
            package.version
        );
        ensure!(
            package.version != previous.version || &pin == previous,
            "package {} version {} differs from its pin",
            package.id,
            package.version
        );
    }
    let summary = PackagePlan {
        id: package.id.clone(),
        version: package.version,
        installed_version: previous.map(|pin| pin.version),
        changed: previous != Some(&pin),
        recipes: package.recipes.keys().cloned().collect(),
        refreshed: 0,
        conflicts: 0,
    };
    update_contributions(
        &mut change.prefabs,
        previous.map(|pin| &pin.prefabs),
        &package.prefabs,
        "prefab",
    )?;
    update_contributions(
        &mut change.recipes,
        previous.map(|pin| &pin.recipes),
        &package.recipes,
        "recipe",
    )?;
    for (id, definition) in &package.recipes {
        if let Some(old) = project.recipes.get(id) {
            ensure!(
                old == definition || definition.revision > old.revision,
                "changed recipe {id:?} requires a revision after {}",
                old.revision
            );
        }
    }
    change.pins.insert(package.id.clone(), pin);
    Ok(summary)
}

fn update_contributions<T: Clone + Serialize>(
    current: &mut BTreeMap<String, T>,
    owned: Option<&BTreeMap<String, String>>,
    provided: &BTreeMap<String, T>,
    kind: &str,
) -> Result<()> {
    if let Some(owned) = owned {
        for (id, expected) in owned {
            ensure!(
                provided.contains_key(id),
                "package upgrade removes {kind} {id:?}"
            );
            let existing = current.get(id).context("missing installed contribution")?;
            ensure!(
                fingerprint(existing)? == *expected,
                "local edits to package {kind} {id:?} would be lost"
            );
        }
    }
    for id in provided.keys() {
        ensure!(
            !current.contains_key(id) || owned.is_some_and(|owned| owned.contains_key(id)),
            "package {kind} {id:?} collides with an existing contribution"
        );
    }
    current.extend(provided.clone());
    Ok(())
}

fn validate_bindings(
    project: &Project,
    package: &RecipePackage,
    pins: &RecipePackagePins,
    catalog: &RecipeCatalog<'_>,
    resolved: &ResolvedPrefabLibrary,
) -> Result<()> {
    let prefab_refs = package
        .recipes
        .values()
        .map(|recipe| recipe.prefab.as_str())
        .chain(package.prefabs.values().flat_map(|prefab| {
            prefab
                .instances
                .iter()
                .map(|instance| instance.prefab.as_str())
                .chain(
                    prefab
                        .entities
                        .iter()
                        .flat_map(crate::script_properties::prefab_references)
                        .map(|(_, id)| id),
                )
        }));
    for prefab in prefab_refs {
        for (id, pin) in pins {
            if id != &package.id && pin.prefabs.contains_key(prefab) {
                ensure!(
                    package.dependencies.contains_key(id),
                    "prefab {prefab:?} requires a dependency pin for {id:?}"
                );
            }
        }
    }
    let mut validated = BTreeSet::new();
    let mut validate_asset = |asset: &zeph_asset::AssetId| -> Result<()> {
        package.require("mesh_assets")?;
        if validated.insert(asset.clone()) {
            if asset.as_str().starts_with("anim/") {
                project.validate_package_skin(asset)?;
            } else {
                project.validate_package_mesh(asset)?;
            }
        }
        Ok(())
    };
    for prefab in package.prefabs.keys() {
        let entities = resolved.entities(prefab)?;
        crate::script_properties::validate_prefab_references(entities, catalog.prefabs)?;
        for entity in entities {
            if let Some(EntityVisual::Mesh { asset, .. } | EntityVisual::Skinned { asset, .. }) =
                &entity.visual
            {
                validate_asset(asset)?;
            }
        }
    }
    for recipe in package.recipes.keys() {
        let expansion = catalog.expand(recipe, &RecipeValues::new())?;
        for asset in &expansion.assets {
            validate_asset(asset)?;
        }
        let mut instance = PrefabInstance::new("anchor".into(), expansion.prefab);
        instance.overrides = expansion.overrides;
        let mut scene = EntityScene {
            entities: vec![Entity {
                id: instance.anchor.clone(),
                name: expansion.title,
                parent: None,
                transform: Default::default(),
                visual: None,
                components: Default::default(),
            }],
            prefab_instances: vec![instance],
            ..Default::default()
        };
        scene
            .resolve_prefabs_with(resolved)
            .and_then(|()| scene.resolve_behavior_graphs(project.behavior_graphs()))
            .and_then(|()| scene.validate())
            .with_context(|| format!("validate default placement for recipe {recipe:?}"))?;
        project.entity_vertex_count(&scene)?;
    }
    Ok(())
}

fn refresh_scenes(
    project: &Project,
    recipe_owners: &BTreeMap<&str, usize>,
    catalog: &RecipeCatalog<'_>,
    resolved: &ResolvedPrefabLibrary,
    pending: &PendingEntityAssets,
    summaries: &mut [PackagePlan],
) -> Result<Vec<(usize, EntityScene)>> {
    let mut scenes = Vec::new();
    let prefabs_changed = &project.prefabs != catalog.prefabs;
    for (index, scene) in project.scenes.iter().enumerate() {
        let Some(source) = scene
            .entities()
            .filter(|scene| !scene.prefab_instances.is_empty())
        else {
            continue;
        };
        let mut draft = source.clone();
        let mut refreshed = false;
        for instance in &mut draft.prefab_instances {
            let Some(recipe) = instance.recipe.as_ref() else {
                continue;
            };
            let Some(&owner) = recipe_owners.get(recipe.recipe.as_str()) else {
                continue;
            };
            if project.recipes.get(&recipe.recipe) == catalog.recipes.get(&recipe.recipe) {
                continue;
            }
            let (_, conflicts) =
                recipes::refresh_instance(catalog, instance, None).with_context(|| {
                    format!(
                        "refresh package placement {:?} in scene {:?}",
                        instance.anchor, scene.id
                    )
                })?;
            summaries[owner].refreshed += 1;
            summaries[owner].conflicts += conflicts.len();
            refreshed = true;
        }
        if prefabs_changed || refreshed {
            draft
                .resolve_prefabs_with(resolved)
                .and_then(|()| draft.resolve_behavior_graphs(project.behavior_graphs()))
                .and_then(|()| draft.validate())
                .with_context(|| format!("resolve scene {:?} after package upgrade", scene.id))?;
            project.validate_entity_assets_with_pending(index, &draft, pending, None)?;
            if &draft != source {
                scenes.push((index, draft));
            }
        }
    }
    Ok(scenes)
}

#[cfg(test)]
mod tests;
