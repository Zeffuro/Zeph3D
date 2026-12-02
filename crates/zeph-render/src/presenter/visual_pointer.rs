use anyhow::{Context, Result, ensure};
use zeph_rhi::Extent;
use zeph_scene::EntityId;

use super::SceneRenderer;
use crate::behavior_machine_runtime::BehaviorMachines;

impl SceneRenderer {
    pub fn uses_pointer_outlines(&self) -> bool {
        self.surfaces.uses_hover_outlines()
    }

    pub fn uses_visual_pointer(&self) -> bool {
        self.behavior_visual_pointer || self.uses_pointer_outlines()
    }

    /// Resolves the foremost visual in the last displayed frame, in render pixels.
    pub fn update_pointer_outline(&mut self, extent: Extent, cursor: Option<[f64; 2]>) -> bool {
        self.uses_pointer_outlines() && self.update_visual_pointer(extent, cursor)
    }

    /// Samples pointer coverage from the displayed geometry for the next fixed tick.
    /// Returns whether an outline changed.
    pub fn update_visual_pointer(&mut self, extent: Extent, cursor: Option<[f64; 2]>) -> bool {
        if !self.uses_visual_pointer() {
            return false;
        }
        let hovered = cursor.and_then(|point| {
            if self.menu().is_some_and(|menu| {
                let ui = menu.ui();
                menu.captures_gameplay()
                    || ui.layer_policy().capture_pointer
                    || ui.captures(0)
                    || ui.has_pointer_target(point.map(|n| n as f32))
            }) {
                return None;
            }
            let frame = self.authored_pick_frame(extent)?;
            let (entity, depth) =
                frame.closest_covered(point, |entity| self.surfaces.hover_sprite_mask(entity))?;
            if let Some(terrain) = self.terrain_hit(extent, point) {
                let clip = glam::Mat4::from_cols_array_2d(&frame.view().clip_from_world())
                    * glam::Vec3::from_array(terrain).extend(1.0);
                if clip.w > 0.0 && clip.z / clip.w > depth + 1e-5 {
                    return None;
                }
            }
            Some(entity)
        });
        self.set_gameplay_visual_pointer(hovered);
        self.surfaces.set_hovered_outline(hovered)
    }

    pub(crate) fn gameplay_visual_pointer(&self) -> Option<EntityId> {
        if !self.behavior_visual_pointer {
            return None;
        }
        self.runtime
            .as_ref()?
            .read_fixed_gameplay::<BehaviorMachines, _>(BehaviorMachines::pointer_target)
            .flatten()
    }

    pub(crate) fn gameplay_visual_pointer_name(&self, entity: EntityId) -> Option<&str> {
        self.authored_geometry.as_ref()?.name(entity)
    }

    pub(crate) fn replay_visual_pointer(&mut self, target: Option<&str>) -> Result<()> {
        let entity = target
            .map(|name| {
                self.authored_geometry
                    .as_ref()
                    .and_then(|geometry| geometry.entities().find(|(_, id)| *id == name))
                    .map(|(entity, _)| entity)
                    .with_context(|| format!("unknown recorded visual pointer target {name:?}"))
            })
            .transpose()?;
        ensure!(
            self.set_gameplay_visual_pointer(entity),
            "recorded visual pointer target has no gameplay pointer listener"
        );
        Ok(())
    }

    fn set_gameplay_visual_pointer(&mut self, target: Option<EntityId>) -> bool {
        let mut accepted = false;
        if self.behavior_visual_pointer
            && let Some(runtime) = &mut self.runtime
        {
            runtime.update_fixed_gameplay::<BehaviorMachines>(|machines| {
                accepted = machines.set_pointer_target(target);
            });
        }
        accepted
    }
}
