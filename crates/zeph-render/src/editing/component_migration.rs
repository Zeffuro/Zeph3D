use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::{Entity, EntityOverride, Geometry, Project, components::ComponentRecord};

use super::EditSession;

pub struct ComponentMigration {
    steps: Vec<ComponentMigrationStep>,
    manifest: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
pub struct ComponentMigrationStep {
    pub component: String,
    pub from_version: u32,
    pub to_version: u32,
    pub scene_entities: usize,
    pub prefab_entities: usize,
    pub instance_overrides: usize,
    pub recipe_overrides: usize,
    pub package_entities_preserved: usize,
}

impl ComponentMigrationStep {
    pub fn upgraded(&self) -> usize {
        self.scene_entities + self.prefab_entities + self.instance_overrides + self.recipe_overrides
    }
}

impl ComponentMigration {
    pub fn steps(&self) -> &[ComponentMigrationStep] {
        &self.steps
    }

    pub fn manifest(&self) -> Option<&[u8]> {
        self.manifest.as_deref()
    }

    pub fn output_path(project_dir: &Path, path: &Path) -> Result<std::path::PathBuf> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        let parent = fs::canonicalize(parent.unwrap_or_else(|| Path::new(".")))
            .context("resolve migration output directory")?;
        ensure!(
            parent == fs::canonicalize(project_dir).context("resolve project directory")?,
            "choose a new manifest in the current project directory"
        );
        ensure!(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
            "migration output must have a .json filename"
        );
        Ok(parent.join(
            path.file_name()
                .context("migration output has no filename")?,
        ))
    }
}

#[derive(Clone, Copy)]
enum Location {
    Scene,
    Prefab,
    Instance,
    Recipe,
    Package,
}

#[derive(Default)]
struct MigrationLog(BTreeMap<(String, u32, u32), ComponentMigrationStep>);

impl MigrationLog {
    fn upgrade(
        &mut self,
        record: &ComponentRecord,
        location: Location,
    ) -> Result<Option<ComponentRecord>> {
        let Some(updated) = record.migrated()? else {
            return Ok(None);
        };
        let component = record.id();
        let from_version = record.version();
        let to_version = updated.version();
        let step = self
            .0
            .entry((component.to_owned(), from_version, to_version))
            .or_insert_with(|| ComponentMigrationStep {
                component: component.to_owned(),
                from_version,
                to_version,
                scene_entities: 0,
                prefab_entities: 0,
                instance_overrides: 0,
                recipe_overrides: 0,
                package_entities_preserved: 0,
            });
        *match location {
            Location::Scene => &mut step.scene_entities,
            Location::Prefab => &mut step.prefab_entities,
            Location::Instance => &mut step.instance_overrides,
            Location::Recipe => &mut step.recipe_overrides,
            Location::Package => &mut step.package_entities_preserved,
        } += 1;
        Ok((!matches!(location, Location::Package)).then_some(updated))
    }

    fn entity(&mut self, entity: &mut Entity, location: Location) -> Result<bool> {
        let mut replacements = Vec::new();
        for record in entity.components.iter() {
            if let Some(record) = self
                .upgrade(record, location)
                .with_context(|| format!("migrate components on entity {:?}", entity.id))?
            {
                replacements.push(record);
            }
        }
        let changed = !replacements.is_empty();
        for record in replacements {
            let id = record.id().to_owned();
            entity.components.replace(&id, Some(record));
        }
        Ok(changed)
    }

    fn overrides(
        &mut self,
        overrides: &mut BTreeMap<String, EntityOverride>,
        location: Location,
    ) -> Result<bool> {
        let mut changed = false;
        for (member, edits) in overrides {
            for record in edits.components.values_mut().flatten() {
                if let Some(updated) = self
                    .upgrade(record, location)
                    .with_context(|| format!("migrate components in overrides for {member:?}"))?
                {
                    *record = updated;
                    changed = true;
                }
            }
        }
        Ok(changed)
    }
}

impl EditSession {
    pub fn preview_component_migration(&self) -> Result<ComponentMigration> {
        ensure!(
            !self.has_active_transaction(),
            "finish or cancel the current edit first"
        );
        let project = self.project();
        let mut log = MigrationLog::default();
        let mut prefabs = project.prefabs.clone();
        let mut prefabs_changed = false;
        for (id, definition) in &mut prefabs {
            let owned = project
                .recipe_packages
                .values()
                .any(|pin| pin.prefabs.contains_key(id));
            let location = if owned {
                Location::Package
            } else {
                Location::Prefab
            };
            for entity in &mut definition.entities {
                prefabs_changed |= log
                    .entity(entity, location)
                    .with_context(|| format!("prefab {id:?}"))?;
            }
        }
        let mut scenes = Vec::new();
        for (index, scene) in project.scenes.iter().enumerate() {
            let Some(source) = scene.entities() else {
                continue;
            };
            let mut draft = source.clone();
            let mut changed = false;
            for entity in &mut draft.entities {
                if source.prefab_member(&entity.id).is_none() {
                    changed |= log
                        .entity(entity, Location::Scene)
                        .with_context(|| format!("scene {:?}", scene.id))?;
                }
            }
            for instance in &mut draft.prefab_instances {
                changed |= log
                    .overrides(&mut instance.overrides, Location::Instance)
                    .with_context(|| {
                        format!(
                            "scene {:?}, prefab instance {:?}",
                            scene.id, instance.anchor
                        )
                    })?;
                if let Some(recipe) = &mut instance.recipe {
                    changed |= log
                        .overrides(&mut recipe.generated, Location::Recipe)
                        .with_context(|| {
                            format!(
                                "scene {:?}, recipe instance {:?}",
                                scene.id, instance.anchor
                            )
                        })?;
                }
            }
            if changed {
                scenes.push((index, draft));
            }
        }
        let steps = log.0.into_values().collect();
        if !prefabs_changed && scenes.is_empty() {
            return Ok(ComponentMigration {
                steps,
                manifest: None,
            });
        }

        let mut manifest = serde_json::to_value(project)?;
        if prefabs_changed {
            manifest["prefabs"] = serde_json::to_value(prefabs)?;
        }
        for (index, scene) in scenes {
            manifest["scenes"][index]["geometry"] =
                serde_json::to_value(Geometry::Entities(scene))?;
        }
        let mut manifest = serde_json::to_vec_pretty(&manifest)?;
        manifest.push(b'\n');
        Project::read_manifest(manifest.as_slice()).context("validate migrated manifest")?;
        Ok(ComponentMigration {
            steps,
            manifest: Some(manifest),
        })
    }
}
