use glam::{Mat4, Vec2, Vec3};

use crate::{EntityId, Extraction, Runtime};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerArea {
    Rectangle { half_size: Vec2 },
    Box { half_size: Vec3 },
}

impl Runtime {
    /// Visits visible areas at the current display sample using entity transforms.
    pub fn with_visible_pointer_areas<T>(
        &self,
        read: impl FnOnce(&mut dyn Iterator<Item = (EntityId, PointerArea, Mat4)>) -> T,
    ) -> T {
        let extraction = self
            .resources
            .get::<Extraction>()
            .expect("extraction resource");
        let mut query = self.world.query::<PointerArea>();
        let mut visible = query.iter().filter_map(|(entity, area)| {
            let node = &extraction.nodes[*extraction.indices.get(&entity)?];
            node.extracted_visible
                .then_some((entity, *area, node.global))
        });
        read(&mut visible)
    }

    /// Checks live visibility before or after extraction.
    pub fn is_visible_pointer_area(&self, entity: EntityId) -> bool {
        if self.world.get::<PointerArea>(entity).is_err() {
            return false;
        }
        let extraction = self
            .resources
            .get::<Extraction>()
            .expect("extraction resource");
        extraction.is_effectively_visible(entity)
    }
}
