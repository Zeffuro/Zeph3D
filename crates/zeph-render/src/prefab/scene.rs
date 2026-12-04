use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result, ensure};

use crate::{
    Entity, EntityScene, MAX_SCENE_ENTITIES, RECIPE_VERSION, entity_scene::validate_entity_id,
};

use super::{
    PrefabLibrary, PrefabMember, ResolvedPrefabLibrary,
    overrides::same_entity,
    resolve::{MAX_PREFAB_INSTANCES, generated_id, remap},
};

impl EntityScene {
    pub fn prefab_member(&self, id: &str) -> Option<&PrefabMember> {
        self.prefab_members.get(id)
    }

    pub fn resolve_prefabs(&mut self, library: &PrefabLibrary) -> Result<()> {
        self.resolve_prefabs_with(&ResolvedPrefabLibrary::new(library)?)
    }

    pub(crate) fn resolve_prefabs_with(&mut self, library: &ResolvedPrefabLibrary) -> Result<()> {
        if self.prefab_instances.is_empty() && self.resolved_prefab_anchors.is_empty() {
            self.retain_editor_states();
            return self.validate();
        }
        self.ensure_prefab_members_synced()?;
        ensure!(
            self.entities.len() <= MAX_SCENE_ENTITIES,
            "entity scene is limited to {MAX_SCENE_ENTITIES} entities"
        );
        ensure!(
            self.prefab_instances.len() <= MAX_PREFAB_INSTANCES,
            "entity scene is limited to {MAX_PREFAB_INSTANCES} prefab instances"
        );
        let authored: Vec<_> = self
            .entities
            .iter()
            .filter(|entity| !self.prefab_members.contains_key(&entity.id))
            .collect();
        let mut occupied: HashSet<_> = authored.iter().map(|entity| entity.id.clone()).collect();
        let mut bindings = HashMap::with_capacity(self.prefab_instances.len());
        let mut entity_count = authored.len();
        for instance in &self.prefab_instances {
            let anchor = instance.anchor.as_str();
            if let Some(recipe) = &instance.recipe {
                validate_entity_id(&recipe.recipe)
                    .with_context(|| format!("invalid recipe ID at anchor {anchor:?}"))?;
                ensure!(
                    recipe.version == RECIPE_VERSION && recipe.revision > 0,
                    "invalid recipe provenance version {} or revision {} at anchor {anchor:?}",
                    recipe.version,
                    recipe.revision
                );
            }
            ensure!(
                occupied.contains(anchor),
                "missing prefab instance anchor {anchor:?}"
            );
            let templates = library
                .entities(&instance.prefab)
                .with_context(|| format!("prefab instance at anchor {anchor:?}"))?;
            ensure!(
                bindings.insert(anchor, (instance, templates)).is_none(),
                "duplicate prefab instance anchor {anchor:?}"
            );
            entity_count += templates.len();
            ensure!(
                entity_count <= MAX_SCENE_ENTITIES,
                "prefab instances expand the scene beyond the limit of {MAX_SCENE_ENTITIES} entities"
            );
        }

        let mut entities = Vec::with_capacity(entity_count);
        let mut prefab_members = BTreeMap::new();
        let mut resolved_prefab_anchors = BTreeSet::new();
        for entity in authored {
            entities.push(entity.clone());
            let Some(&(instance, templates)) = bindings.get(entity.id.as_str()) else {
                continue;
            };
            let anchor = entity.id.as_str();
            let sources: HashSet<_> = templates.iter().map(|source| source.id.as_str()).collect();
            for path in instance.overrides.keys() {
                ensure!(
                    sources.contains(path.as_str()),
                    "orphan prefab override {path:?} at anchor {anchor:?}"
                );
            }
            resolved_prefab_anchors.insert(anchor.to_owned());
            for source in templates {
                let base = remap(source, |path| generated_id(anchor, path), Some(anchor))?;
                ensure!(
                    occupied.insert(base.id.clone()),
                    "generated prefab ID collision {:?} at anchor {anchor:?} for {:?}",
                    base.id,
                    source.id,
                );
                let mut resolved = base.clone();
                if let Some(overrides) = instance.overrides.get(&source.id) {
                    overrides
                        .apply_to(&mut resolved)
                        .with_context(|| format!("apply prefab overrides to {:?}", resolved.id))?;
                    resolved.components.clear_resolved_behavior_graph();
                }
                entities.push(resolved.clone());
                prefab_members.insert(
                    base.id.clone(),
                    PrefabMember {
                        anchor: anchor.to_owned(),
                        source: source.id.clone(),
                        base,
                        resolved,
                    },
                );
            }
        }

        let mut draft = Self {
            entities,
            prefab_instances: self.prefab_instances.clone(),
            character: self.character.clone(),
            navigation: self.navigation.clone(),
            duel: self.duel.clone(),
            particle_emitters: self.particle_emitters.clone(),
            sensor_connections: self.sensor_connections.clone(),
            gameplay_values: self.gameplay_values.clone(),
            script_visual_pointer_events: self.script_visual_pointer_events,
            world_selection: self.world_selection,
            terrain: self.terrain.clone(),
            editor_states: self.editor_states.clone(),
            prefab_members,
            resolved_prefab_anchors,
        };
        draft.sensor_connections.retain(|id, _| {
            !self.prefab_members.contains_key(id)
                || draft
                    .prefab_members
                    .get(id)
                    .is_some_and(|member| member.resolved.components.collider_2d().is_some())
        });
        draft.retain_editor_states();
        draft.validate()?;
        *self = draft;
        Ok(())
    }

    pub fn update_prefab_overrides(&mut self, before: &Self) -> Result<()> {
        ensure!(
            self.prefab_instances == before.prefab_instances
                && self.prefab_members == before.prefab_members
                && self.resolved_prefab_anchors == before.resolved_prefab_anchors,
            "ordinary entity edits cannot change prefab bindings"
        );
        if self.prefab_instances.is_empty() {
            return Ok(());
        }
        before.ensure_prefab_members_synced()?;
        let rows = rows_by_id(&self.entities)?;
        let mut instances = self.prefab_instances.clone();
        let mut bindings = HashMap::with_capacity(instances.len());
        for instance in &mut instances {
            ensure!(
                rows.contains_key(instance.anchor.as_str()),
                "detach prefab instance {:?} before removing its anchor",
                instance.anchor
            );
            ensure!(
                bindings
                    .insert(instance.anchor.as_str(), &mut instance.overrides)
                    .is_none(),
                "duplicate prefab instance anchor {:?}",
                instance.anchor
            );
        }
        let mut members = self.prefab_members.clone();
        for (id, member) in &mut members {
            let after = rows
                .get(id.as_str())
                .with_context(|| format!("detach prefab instance before removing member {id:?}"))?;
            ensure!(
                after.parent == member.resolved.parent,
                "detach prefab instance before reparenting member {id:?}"
            );
            if same_entity(&member.resolved, after) {
                continue;
            }
            let overrides = bindings
                .get_mut(member.anchor.as_str())
                .with_context(|| format!("missing linked prefab at anchor {:?}", member.anchor))?;
            let patch = overrides.entry(member.source.clone()).or_default();
            patch.record_changes(&member.base, &member.resolved, after);
            if patch.is_empty() {
                overrides.remove(member.source.as_str());
            }
            member.resolved.clone_from(after);
        }

        self.prefab_instances = instances;
        self.prefab_members = members;
        Ok(())
    }

    pub fn detach_prefab(&mut self, anchor: &str) -> Result<()> {
        let index = self
            .prefab_instances
            .iter()
            .position(|instance| instance.anchor == anchor)
            .with_context(|| format!("unknown prefab instance at anchor {anchor:?}"))?;
        ensure!(
            self.resolved_prefab_anchors.contains(anchor),
            "resolve prefab instance at anchor {anchor:?} before detaching"
        );
        self.ensure_prefab_members_synced()?;
        self.prefab_instances.remove(index);
        self.prefab_members
            .retain(|_, member| member.anchor != anchor);
        self.resolved_prefab_anchors.remove(anchor);
        Ok(())
    }

    pub(crate) fn ensure_prefab_members_synced(&self) -> Result<()> {
        if self.resolved_prefab_anchors.is_empty() {
            return Ok(());
        }
        let rows = rows_by_id(&self.entities)?;
        for anchor in &self.resolved_prefab_anchors {
            ensure!(
                rows.contains_key(anchor.as_str()),
                "detach prefab instance {anchor:?} before removing its anchor"
            );
        }
        for (id, member) in &self.prefab_members {
            ensure!(
                rows.get(id.as_str())
                    .is_some_and(|entity| same_entity(&member.resolved, entity)),
                "unsynced edit to linked prefab member {id:?}"
            );
        }
        Ok(())
    }
}

fn rows_by_id(entities: &[Entity]) -> Result<HashMap<&str, &Entity>> {
    ensure!(
        entities.len() <= MAX_SCENE_ENTITIES,
        "entity scene is limited to {MAX_SCENE_ENTITIES} entities"
    );
    let mut rows = HashMap::with_capacity(entities.len());
    for row in entities {
        ensure!(
            rows.insert(row.id.as_str(), row).is_none(),
            "duplicate entity ID {:?}",
            row.id
        );
    }
    Ok(rows)
}
