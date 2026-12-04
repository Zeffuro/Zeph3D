use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, CookedAssetDir, Texture};
use zeph_ui::Widget;

use crate::{BehaviorStateMachine, GameplayValue, GameplayValueAction, Project};

use super::super::RuntimeUi;

const MAX_ITEM_ICON_RESIDENT_BYTES: u64 = 32 * 1024 * 1024;

impl Project {
    pub(crate) fn collect_item_icon_texture_ids(&self) -> Result<BTreeSet<AssetId>> {
        let mut icons = BTreeSet::new();
        let mut collect = |value| collect_icons(&mut icons, value);
        for value in self.game_variables.values() {
            collect(value);
        }
        for root in self.authored_runtime_ui_roots() {
            for binding in root.gameplay_actions.values() {
                if let GameplayValueAction::Set { value } = &binding.action {
                    collect(value);
                }
            }
        }
        for graph in self.behavior_graphs.values() {
            for value in writes(graph) {
                collect(value);
            }
        }
        for scene in self.scenes.iter().filter_map(crate::Scene::entities) {
            for value in scene.gameplay_values.values() {
                collect(value);
            }
            for connection in
                scene
                    .sensor_connections
                    .values()
                    .flatten()
                    .chain(scene.character.iter().flat_map(|character| {
                        character
                            .colliders
                            .iter()
                            .flat_map(|collider| &collider.connections)
                    }))
            {
                if let GameplayValueAction::Set { value } = &connection.action {
                    collect(value);
                }
            }
        }
        for entity in self
            .scenes
            .iter()
            .filter_map(crate::Scene::entities)
            .flat_map(|scene| &scene.entities)
            .chain(self.prefabs.values().flat_map(|prefab| &prefab.entities))
        {
            if let Some(graph) = entity.components.effective_behavior_state_machine() {
                for value in writes(graph) {
                    collect(value);
                }
            }
            if let Some(trigger) = entity.components.box_trigger_3d() {
                for connection in &trigger.connections {
                    if let GameplayValueAction::Set { value } = &connection.action {
                        collect(value);
                    }
                }
            }
        }
        icons.into_iter().map(AssetId::parse).collect()
    }

    pub(crate) fn load_edited_item_icons(&mut self) -> Result<()> {
        let ids = self.collect_item_icon_texture_ids()?;
        let mut added = ids.difference(&self.item_icon_textures).peekable();
        if added.peek().is_some() {
            let root = self
                .cooked_asset_root
                .as_deref()
                .context("project has no cooked assets directory")?;
            let loaded = self.read_item_icon_textures(&CookedAssetDir::open(root)?, added, &ids)?;
            self.textures.extend(loaded);
        }
        self.item_icon_textures = ids;
        Ok(())
    }

    pub(crate) fn read_item_icon_textures<'a>(
        &self,
        directory: &CookedAssetDir,
        read: impl Iterator<Item = &'a AssetId>,
        all: &BTreeSet<AssetId>,
    ) -> Result<HashMap<AssetId, Texture>> {
        let mut remaining = MAX_ITEM_ICON_RESIDENT_BYTES;
        let mut textures = HashMap::new();
        for id in read {
            let texture = directory
                .load_texture(id)
                .with_context(|| format!("item icon {id}"))?;
            ensure!(
                self.textures
                    .get(id)
                    .is_none_or(|resident| *resident == texture),
                "Item icon {id} changed on disk. Reopen the project to load the new texture"
            );
            reserve_icon(&mut remaining, id, &texture)?;
            textures.insert(id.clone(), texture);
        }
        for id in all {
            if !textures.contains_key(id) {
                let texture = self
                    .textures
                    .get(id)
                    .with_context(|| format!("item icon {id} was not loaded"))?;
                reserve_icon(&mut remaining, id, texture)?;
            }
        }
        Ok(textures)
    }

    pub(crate) fn validate_item_icon_budget(&self) -> Result<()> {
        let mut remaining = MAX_ITEM_ICON_RESIDENT_BYTES;
        for id in &self.item_icon_textures {
            if let Some(texture) = self.textures.get(id) {
                reserve_icon(&mut remaining, id, texture)?;
            }
        }
        Ok(())
    }
}

fn reserve_icon(remaining: &mut u64, id: &AssetId, texture: &Texture) -> Result<()> {
    let (_, bytes) = texture
        .mip_payload_layout(0, false)
        .expect("validated texture base mip");
    *remaining = remaining.checked_sub(bytes).with_context(|| format!(
        "Item icons exceed the 32 MiB texture budget at {id}. Use smaller icon textures or reuse icons"
    ))?;
    Ok(())
}

fn collect_icons<'a>(icons: &mut BTreeSet<&'a str>, value: &'a GameplayValue) {
    if let GameplayValue::Items(items) = value {
        icons.extend(
            items
                .as_slice()
                .iter()
                .filter_map(|row| row.icon.as_deref()),
        );
    }
}

fn writes(graph: &BehaviorStateMachine) -> impl Iterator<Item = &GameplayValue> {
    graph
        .states
        .iter()
        .flat_map(|state| state.on_enter.iter().map(|write| &write.value))
}

impl RuntimeUi {
    pub(crate) fn bind_item_icon_textures(&mut self, project: &Project) {
        let document = self.menu.ui().document();
        if !document.nodes.iter().any(|node| {
            matches!(
                node.kind,
                Widget::ItemList {
                    show_icons: true,
                    ..
                }
            )
        }) {
            return;
        }
        for id in project
            .item_icon_textures
            .iter()
            .chain(document.image_textures())
        {
            if let Some(texture) = project.textures.get(id) {
                self.images.register_item_icon(id, texture.dimensions());
            }
        }
    }
}
