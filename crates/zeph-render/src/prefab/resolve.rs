use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, content_hash};

use crate::{BehaviorStateMachine, Entity, EntityScene, entity_scene::validate_entity_id};

use super::{PREFAB_VERSION, PrefabLibrary};

const MAX_PREFABS: usize = 128;
const MAX_PREFAB_ENTITIES: usize = 127;
pub(super) const MAX_PREFAB_INSTANCES: usize = 128;
pub(crate) const MAX_NESTING_DEPTH: usize = 16;

pub(crate) struct ResolvedPrefabLibrary(BTreeMap<String, ExpandedPrefab>);

struct ExpandedPrefab {
    entities: Vec<Entity>,
    depth: usize,
}

struct LibraryResolver<'a> {
    library: &'a PrefabLibrary,
    visiting: HashSet<&'a str>,
    expanded: BTreeMap<String, ExpandedPrefab>,
}

impl ResolvedPrefabLibrary {
    pub(crate) fn new(library: &PrefabLibrary) -> Result<Self> {
        ensure!(
            library.len() <= MAX_PREFABS,
            "prefab library is limited to {MAX_PREFABS} definitions"
        );
        let mut resolver = LibraryResolver {
            library,
            visiting: HashSet::new(),
            expanded: BTreeMap::new(),
        };
        for id in library.keys() {
            validate_entity_id(id).with_context(|| format!("invalid prefab ID {id:?}"))?;
            resolver
                .expand(id, 1)
                .with_context(|| format!("prefab {id:?}"))?;
        }
        Ok(Self(resolver.expanded))
    }

    pub(crate) fn entities(&self, prefab: &str) -> Result<&[Entity]> {
        self.0
            .get(prefab)
            .map(|definition| definition.entities.as_slice())
            .with_context(|| format!("unknown prefab {prefab:?}"))
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn instantiate(&self, prefab: &str, anchor: Entity) -> Result<EntityScene> {
        let members = self.entities(prefab)?;
        let mut entities = Vec::with_capacity(members.len() + 1);
        for source in members {
            let member = remap(
                source,
                |path| generated_id(&anchor.id, path),
                Some(&anchor.id),
            )?;
            entities.push(member);
        }
        entities.insert(0, anchor);
        let scene = EntityScene::new(entities);
        scene.validate()?;
        Ok(scene)
    }

    pub(crate) fn validate_behavior_graphs(
        &self,
        graphs: &BTreeMap<AssetId, BehaviorStateMachine>,
    ) -> Result<()> {
        for (id, prefab) in &self.0 {
            if !prefab
                .entities
                .iter()
                .any(|entity| entity.components.behavior_graph_binding().is_some())
            {
                continue;
            }
            (|| -> Result<()> {
                let entities = prefab
                    .entities
                    .iter()
                    .map(|entity| remap(entity, |path| generated_id(id, path), None))
                    .collect::<Result<Vec<_>>>()?;
                let mut scene = EntityScene::new(entities);
                scene.resolve_behavior_graphs(graphs)?;
                scene.validate()
            })()
            .with_context(|| format!("gameplay graphs in prefab {id:?}"))?;
        }
        Ok(())
    }
}

impl<'a> LibraryResolver<'a> {
    fn expand(&mut self, id: &'a str, depth: usize) -> Result<&ExpandedPrefab> {
        ensure!(
            !self.visiting.contains(id),
            "prefab cycle references {id:?}"
        );
        ensure!(
            depth <= MAX_NESTING_DEPTH,
            "prefab nesting is limited to {MAX_NESTING_DEPTH} levels"
        );
        if self.expanded.contains_key(id) {
            let prefab = &self.expanded[id];
            ensure!(
                depth + prefab.depth - 1 <= MAX_NESTING_DEPTH,
                "prefab nesting is limited to {MAX_NESTING_DEPTH} levels"
            );
            return Ok(prefab);
        }
        self.visiting.insert(id);
        let definition = self
            .library
            .get(id)
            .with_context(|| format!("unknown prefab {id:?}"))?;
        ensure!(
            definition.version == PREFAB_VERSION,
            "unsupported prefab version {} for {id:?}",
            definition.version
        );
        ensure!(
            definition.entities.len() <= MAX_PREFAB_ENTITIES,
            "prefab {id:?} is limited to {MAX_PREFAB_ENTITIES} entities plus its scene anchor"
        );
        let mut authored = EntityScene::new(definition.entities.clone());
        for entity in &mut authored.entities {
            entity.components.clear_resolved_behavior_graph();
        }
        if definition.instances.is_empty() {
            authored.validate()?;
        } else {
            authored.validate_structure()?;
        }
        let mut entities = authored.entities;
        let mut deepest = 1;
        ensure!(
            definition.instances.len() <= MAX_PREFAB_INSTANCES,
            "prefab {id:?} is limited to {MAX_PREFAB_INSTANCES} nested instances"
        );
        let mut anchors = HashSet::with_capacity(definition.instances.len());
        for placement in &definition.instances {
            ensure!(
                definition
                    .entities
                    .iter()
                    .any(|entity| entity.id == placement.anchor),
                "missing nested prefab anchor {:?} in {id:?}",
                placement.anchor
            );
            ensure!(
                anchors.insert(&placement.anchor),
                "duplicate nested prefab anchor {:?} in {id:?}",
                placement.anchor
            );
            let nested = self.expand(&placement.prefab, depth + 1).with_context(|| {
                format!("nested prefab at anchor {:?} in {id:?}", placement.anchor)
            })?;
            deepest = deepest.max(nested.depth + 1);
            ensure!(
                entities.len() + nested.entities.len() <= MAX_PREFAB_ENTITIES,
                "prefab {id:?} expands beyond the limit of {MAX_PREFAB_ENTITIES} entities plus its scene anchor"
            );
            for source in &nested.entities {
                entities.push(remap(
                    source,
                    |path| format!("{}/{path}", placement.anchor),
                    Some(&placement.anchor),
                )?);
            }
        }
        if !definition.instances.is_empty() {
            // Expanded paths are local to the prefab until an instance supplies its scene anchor.
            EntityScene::new(
                entities
                    .iter()
                    .map(|entity| remap(entity, |path| generated_id(id, path), None))
                    .collect::<Result<Vec<_>>>()?,
            )
            .validate()?;
        }
        self.visiting.remove(id);
        self.expanded.insert(
            id.to_owned(),
            ExpandedPrefab {
                entities,
                depth: deepest,
            },
        );
        Ok(&self.expanded[id])
    }
}

pub(super) fn remap(
    source: &Entity,
    remap_id: impl Fn(&str) -> String,
    root_parent: Option<&str>,
) -> Result<Entity> {
    let mut entity = source.clone();
    entity.id = remap_id(&source.id);
    entity.parent = source
        .parent
        .as_deref()
        .map(&remap_id)
        .or_else(|| root_parent.map(str::to_owned));
    entity
        .components
        .remap_entity_references(|source| Some(remap_id(source)))?;
    Ok(entity)
}

pub(super) fn generated_id(anchor: &str, path: &str) -> String {
    let hash = content_hash(format!("zeph-prefab-v1/{anchor}/{path}").as_bytes());
    let mut id = String::with_capacity(35);
    id.push_str("pf-");
    for byte in &hash[..16] {
        write!(&mut id, "{byte:02x}").expect("writing to a String cannot fail");
    }
    id
}
