use std::collections::{HashMap, HashSet};

use anyhow::{Result, ensure};

use crate::{EntityScene, MAX_SCENE_ENTITIES};

use super::{ResolvedPrefabLibrary, resolve::generated_id};

pub(crate) enum Placement<'a> {
    Sibling,
    Under(Option<&'a str>),
}

pub(crate) struct Subtrees<'a> {
    pub indices: Vec<usize>,
    pub ids: HashSet<&'a str>,
}

impl EntityScene {
    pub(crate) fn select_subtrees(&self, ids: &[String]) -> Result<Subtrees<'_>> {
        ensure!(
            !ids.is_empty() && ids.len() <= self.entities.len(),
            "select entities to copy"
        );
        let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
        ensure!(selected.len() == ids.len(), "duplicate target ID");
        let known: HashSet<_> = self
            .entities
            .iter()
            .map(|entity| entity.id.as_str())
            .collect();
        for id in &selected {
            ensure!(known.contains(id), "unknown entity {id:?}");
        }
        let mut subtree = Subtrees {
            indices: Vec::new(),
            ids: HashSet::new(),
        };
        for index in self.ordered()? {
            let entity = &self.entities[index];
            if selected.contains(entity.id.as_str())
                || entity
                    .parent
                    .as_deref()
                    .is_some_and(|id| subtree.ids.contains(id))
            {
                subtree.indices.push(index);
                subtree.ids.insert(entity.id.as_str());
            }
        }
        Ok(subtree)
    }

    pub(crate) fn insert_subtrees(
        &mut self,
        source: &EntityScene,
        indices: &[usize],
        placement: Placement<'_>,
        library: Option<&ResolvedPrefabLibrary>,
    ) -> Result<()> {
        ensure!(
            self.entities.len() + indices.len() <= MAX_SCENE_ENTITIES,
            "copying the branches would exceed {MAX_SCENE_ENTITIES} entities"
        );
        let mut occupied: HashSet<_> = self
            .entities
            .iter()
            .map(|entity| entity.id.clone())
            .collect();
        if let Placement::Under(Some(parent)) = placement {
            ensure!(occupied.contains(parent), "unknown paste parent {parent:?}");
        }
        let mut copies = HashMap::<&str, String>::with_capacity(indices.len());
        let mut authored = Vec::new();
        for &index in indices {
            let entity = &source.entities[index];
            let copied_parent = entity.parent.as_deref().and_then(|id| copies.get(id));
            let copied_anchor = source.prefab_member(&entity.id).and_then(|member| {
                copies
                    .get(member.anchor.as_str())
                    .map(|anchor| (member, anchor))
            });
            let id = match copied_anchor {
                Some((member, anchor)) => {
                    let id = generated_id(anchor, &member.source);
                    ensure!(
                        occupied.insert(id.clone()),
                        "generated prefab ID collision {id:?}"
                    );
                    id
                }
                None => next_copy_id(&entity.id, &mut occupied),
            };
            if copied_anchor.is_none() {
                let mut copy = entity.clone();
                copy.id.clone_from(&id);
                copy.parent = match (copied_parent, &placement) {
                    (Some(parent), _) => Some(parent.clone()),
                    (None, Placement::Sibling) => entity.parent.clone(),
                    (None, Placement::Under(parent)) => parent.map(str::to_owned),
                };
                if copied_parent.is_none() && matches!(placement, Placement::Sibling) {
                    copy.name = entity
                        .name
                        .chars()
                        .take(115)
                        .chain(" Copy".chars())
                        .collect();
                }
                authored.push(copy);
            }
            copies.insert(&entity.id, id);
        }

        let remap = |source: &str| copies.get(source).cloned();
        for entity in &mut authored {
            entity.components.remap_entity_references(remap)?;
        }
        let instances: Vec<_> = source
            .prefab_instances
            .iter()
            .filter_map(|instance| {
                copies
                    .get(instance.anchor.as_str())
                    .map(|anchor| (instance, anchor))
            })
            .map(|(instance, anchor)| {
                let mut clone = instance.clone();
                clone.anchor.clone_from(anchor);
                for patch in clone.overrides.values_mut().chain(
                    clone
                        .recipe
                        .iter_mut()
                        .flat_map(|recipe| recipe.generated.values_mut()),
                ) {
                    patch.remap_entity_references(remap)?;
                }
                Ok(clone)
            })
            .collect::<Result<_>>()?;
        for (original, copy) in copies {
            if let Some(emitter) = source.particle_emitters.get(original).copied() {
                self.particle_emitters.insert(copy.clone(), emitter);
            }
            if let Some(connections) = source.sensor_connections.get(original) {
                self.sensor_connections
                    .insert(copy.clone(), connections.clone());
            }
            if let Some(state) = source.editor_states.get(original).copied() {
                self.editor_states.insert(copy, state);
            }
        }
        self.entities.extend(authored);
        if !instances.is_empty() {
            self.prefab_instances.extend(instances);
            self.resolve_prefabs_with(library.expect("selected prefab anchors require a library"))?;
        }
        Ok(())
    }
}

fn next_copy_id(id: &str, occupied: &mut HashSet<String>) -> String {
    if occupied.insert(id.to_owned()) {
        return id.to_owned();
    }
    for number in 1..=MAX_SCENE_ENTITIES + 1 {
        let suffix = if number == 1 {
            "-copy".into()
        } else {
            format!("-copy-{number}")
        };
        let stem = &id[..id.len().min(64 - suffix.len())];
        let candidate = format!("{stem}{suffix}");
        if occupied.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("there are more candidate IDs than entities")
}
