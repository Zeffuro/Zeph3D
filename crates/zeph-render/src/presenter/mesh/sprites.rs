#[cfg(any(feature = "luau", feature = "wasm"))]
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use glam::{Mat4, Vec3};
use zeph_asset::AssetId;
use zeph_rhi::{SPRITE_OUTLINE, Vertex};
use zeph_scene::{DrawInstance, EntityId, Runtime, Visual};

use crate::{
    Project, SpriteAnimation, SpriteAnimationFrame,
    animation_machine::{AnimationMachineClip, AnimationStateMachine, Animator},
    animation_machine_runtime::{self, AnimationMachines, AnimationTarget},
    components::Outline,
    materials::View,
    sprite_facing::SpritePlacement,
};

use super::{EntitySprite, MeshSurfaces, SurfaceKind, SurfaceRange};

#[cfg(all(test, any(feature = "luau", feature = "wasm")))]
mod tests;

#[cfg(any(feature = "luau", feature = "wasm"))]
#[derive(Default)]
pub(super) struct SpawnedSprites {
    first_instance_slot: Option<usize>,
    slots: HashMap<EntityId, usize>,
    free: Vec<usize>,
}

#[derive(Clone)]
pub(super) struct SpriteFrames {
    animation: Arc<SpriteAnimation>,
    dimensions: [f32; 2],
    current: AnimationMachineClip,
}

impl SpriteFrames {
    fn frame(&self) -> &SpriteAnimationFrame {
        let clip = &self.animation.clips[self.current.clip];
        let index = ((self.current.seconds * clip.fps) as usize).min(clip.frames.len() - 1);
        &clip.frames[index]
    }

    fn atlas_uv(&self) -> Option<[[f32; 2]; 2]> {
        let SpriteAnimationFrame::Atlas(rect) = self.frame() else {
            return None;
        };
        let [x, y, width, height] = rect.map(|value| value as f32);
        let [atlas_width, atlas_height] = self.dimensions;
        // Inset to texel centers to avoid filtering across cells at the base mip.
        Some([
            [(x + 0.5) / atlas_width, (y + 0.5) / atlas_height],
            [
                (x + width - 0.5) / atlas_width,
                (y + height - 0.5) / atlas_height,
            ],
        ])
    }
}

impl EntitySprite {
    pub(super) fn append_outline(
        &self,
        project: &Project,
        instance: &DrawInstance,
        view: View,
        runtime: &Runtime,
        outline: Outline,
        vertices: &mut Vec<Vertex>,
    ) -> Option<()> {
        let (texture, _) = self.current_texture();
        let dimensions = project.texture_dimensions(texture)?.map(|axis| axis as f32);
        let [mut min, mut max] = self
            .frames
            .as_ref()
            .and_then(SpriteFrames::atlas_uv)
            .unwrap_or([[0.0, 0.0], [1.0, 1.0]]);
        for axis in 0..2 {
            if min[axis] == max[axis] {
                let half_texel = 0.5 / dimensions[axis];
                min[axis] = (min[axis] - half_texel).max(0.0);
                max[axis] = (max[axis] + half_texel).min(1.0);
            }
        }
        let span = [
            (max[0] - min[0]) * dimensions[0],
            (max[1] - min[1]) * dimensions[1],
        ];
        let radius = outline.width.round();
        let padding = radius + if outline.pixelated { 0.5 } else { 0.0 };
        let [x, y] = span.map(|axis| 1.0 + 2.0 * padding / axis);
        let start = vertices.len();
        let clip = self.placement.clip(instance, view, runtime);
        crate::geometry::quad(clip * Mat4::from_scale(Vec3::new(x, y, 1.0)), vertices);
        for vertex in &mut vertices[start..] {
            vertex.color = outline.rgba();
            vertex.normal_roughness = [
                radius,
                f32::from(u8::from(outline.pixelated)),
                0.0,
                SPRITE_OUTLINE,
            ];
            vertex.view_metallic = [min[0], min[1], max[0], max[1]];
        }
        Some(())
    }

    pub(in crate::presenter) fn texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        std::iter::once(&self.texture).chain(
            self.frames
                .iter()
                .flat_map(|frames| frames.animation.image_textures()),
        )
    }

    pub(in crate::presenter) fn current_texture(&self) -> (&AssetId, bool) {
        match self.frames.as_ref().map(SpriteFrames::frame) {
            Some(SpriteAnimationFrame::Image { texture }) => (texture, false),
            Some(SpriteAnimationFrame::Atlas(_)) => (&self.texture, true),
            None => (&self.texture, false),
        }
    }

    fn append_quad(
        &self,
        index: usize,
        instance: &DrawInstance,
        view: View,
        runtime: &Runtime,
        vertices: &mut Vec<Vertex>,
    ) -> SurfaceRange {
        let start = vertices.len();
        crate::geometry::quad(self.placement.clip(instance, view, runtime), vertices);
        if let Some([min, max]) = self.frames.as_ref().and_then(SpriteFrames::atlas_uv) {
            for vertex in &mut vertices[start..] {
                let [u, v] = vertex.uv;
                vertex.uv = [
                    min[0] + u * (max[0] - min[0]),
                    min[1] + v * (max[1] - min[1]),
                ];
            }
        }
        SurfaceRange {
            start: start as u32,
            end: vertices.len() as u32,
            kind: SurfaceKind::EntitySprite(index),
            separate_uvs: false,
            indexed_solid: false,
        }
    }
}

impl MeshSurfaces {
    pub(crate) fn register_sprite(
        &mut self,
        texture: AssetId,
        placement: SpritePlacement,
    ) -> Visual {
        self.add_sprite(texture, placement, None)
    }

    pub(crate) fn register_animated_sprite(
        &mut self,
        texture: AssetId,
        placement: SpritePlacement,
        animation: Arc<SpriteAnimation>,
        graph: Option<&AnimationStateMachine>,
        dimensions: [u32; 2],
        runtime_entity: Option<&str>,
    ) -> Result<Visual> {
        let (frames, animator) = Self::prepare_animation(animation, graph, dimensions)?;
        if let Some(entity) = runtime_entity {
            self.sprite_machines.add(
                AnimationTarget::Sprite(self.sprites.len() as u32),
                entity,
                animator,
            );
        }
        Ok(self.add_sprite(texture, placement, Some(frames)))
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn register_spawnable_animated_sprite(
        &mut self,
        texture: AssetId,
        placement: SpritePlacement,
        animation: Arc<SpriteAnimation>,
        graph: Option<&AnimationStateMachine>,
        dimensions: [u32; 2],
    ) -> Result<(Visual, Animator)> {
        let (frames, animator) = Self::prepare_animation(animation, graph, dimensions)?;
        let visual = self.add_sprite(texture, placement, Some(frames));
        Ok((visual, animator))
    }

    fn prepare_animation(
        animation: Arc<SpriteAnimation>,
        graph: Option<&AnimationStateMachine>,
        dimensions: [u32; 2],
    ) -> Result<(SpriteFrames, Animator)> {
        animation.validate_texture(dimensions)?;
        let animator = animation_machine_runtime::resolve_sprite(&animation, graph)?;
        let frames = SpriteFrames {
            animation,
            dimensions: dimensions.map(|value| value as f32),
            current: animator.pose().current,
        };
        Ok((frames, animator))
    }

    fn add_sprite(
        &mut self,
        texture: AssetId,
        placement: SpritePlacement,
        frames: Option<SpriteFrames>,
    ) -> Visual {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        assert!(
            self.spawned_sprites.first_instance_slot.is_none(),
            "sprite appearances must be registered before spawning"
        );
        let index = self.sprites.len() as u32;
        self.sprites.push(Some(EntitySprite {
            texture,
            placement,
            frames,
        }));
        Visual::Sprite(index)
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn bind_spawned_sprite(&mut self, template: u32, entity: EntityId) {
        assert!(
            !self.spawned_sprites.slots.contains_key(&entity),
            "spawned sprite has already been bound"
        );
        let sprite = self.sprites[template as usize]
            .as_ref()
            .expect("spawnable sprite template")
            .clone();
        self.spawned_sprites
            .first_instance_slot
            .get_or_insert(self.sprites.len());
        let slot = if let Some(slot) = self.spawned_sprites.free.pop() {
            self.sprites[slot] = Some(sprite);
            slot
        } else {
            let slot = self.sprites.len();
            self.sprites.push(Some(sprite));
            slot
        };
        self.spawned_sprites.slots.insert(entity, slot);
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn set_spawned_sprite_pose(
        &mut self,
        entity: EntityId,
        current: AnimationMachineClip,
    ) {
        if let Some(&slot) = self.spawned_sprites.slots.get(&entity) {
            self.set_sprite_pose(slot as u32, current);
        }
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned_sprite(&mut self, entity: EntityId) {
        if let Some(slot) = self.spawned_sprites.slots.remove(&entity) {
            self.sprites[slot] = None;
            self.spawned_sprites.free.push(slot);
        }
    }

    pub(in crate::presenter) fn take_sprite_machines(&mut self) -> AnimationMachines {
        std::mem::take(&mut self.sprite_machines)
    }

    pub(in crate::presenter) fn sprite_texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        let count = self.sprites.len();
        #[cfg(any(feature = "luau", feature = "wasm"))]
        let count = self.spawned_sprites.first_instance_slot.unwrap_or(count);
        self.sprites[..count]
            .iter()
            .flatten()
            .flat_map(EntitySprite::texture_ids)
    }

    pub(in crate::presenter) fn set_sprite_pose(
        &mut self,
        slot: u32,
        current: AnimationMachineClip,
    ) {
        let sprite = self.sprites[slot as usize]
            .as_mut()
            .expect("active sprite appearance");
        if let Some(sprite) = sprite.frames.as_mut() {
            sprite.current = current;
        }
    }

    pub(in crate::presenter) fn sprite_appearance(
        &self,
        slot: usize,
        entity: EntityId,
    ) -> Result<(usize, &EntitySprite)> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        let slot = self
            .spawned_sprites
            .slots
            .get(&entity)
            .copied()
            .unwrap_or(slot);
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = entity;
        let appearance = self
            .sprites
            .get(slot)
            .and_then(Option::as_ref)
            .context("missing entity sprite appearance")?;
        Ok((slot, appearance))
    }

    pub(in crate::presenter) fn draw_sprite(
        &self,
        slot: usize,
        instance: &DrawInstance,
        view: View,
        runtime: &Runtime,
        vertices: &mut Vec<Vertex>,
    ) -> Result<SurfaceRange> {
        let (slot, appearance) = self.sprite_appearance(slot, instance.entity)?;
        Ok(appearance.append_quad(slot, instance, view, runtime, vertices))
    }

    pub(in crate::presenter) fn append_sprite(
        &mut self,
        index: usize,
        instance: &DrawInstance,
        view: View,
        runtime: &Runtime,
        vertices: &mut Vec<Vertex>,
    ) -> Result<()> {
        let range = self.draw_sprite(index, instance, view, runtime, vertices)?;
        self.frame.ranges.push(range);
        Ok(())
    }
}
