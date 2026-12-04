use crate::{EntityId, Extraction, Runtime};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldSelectable(pub i32);

impl Extraction {
    pub(crate) fn is_effectively_visible(&self, entity: EntityId) -> bool {
        let Some(&index) = self.indices.get(&entity) else {
            return false;
        };
        let mut next = Some(index);
        while let Some(index) = next {
            let node = &self.nodes[index];
            if !node.visible {
                return false;
            }
            next = node.parent;
        }
        true
    }
}

impl Runtime {
    pub fn is_world_selectable_visible(&self, id: EntityId) -> bool {
        self.world.get::<WorldSelectable>(id).is_ok()
            && self
                .resources
                .get::<Extraction>()
                .expect("extraction resource")
                .is_effectively_visible(id)
    }

    pub fn with_visible_world_selectables<T>(
        &self,
        read: impl FnOnce(&mut dyn Iterator<Item = (i32, EntityId)>) -> T,
    ) -> T {
        let extraction = self
            .resources
            .get::<Extraction>()
            .expect("extraction resource");
        let mut query = self.world.query::<WorldSelectable>();
        let mut visible = query.iter().filter_map(|(id, selectable)| {
            extraction
                .is_effectively_visible(id)
                .then_some((selectable.0, id))
        });
        read(&mut visible)
    }
}
