use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use zeph_input::{Action, PlayerActions};
use zeph_rhi::{Extent, Vertex};
use zeph_scene::EntityId;

use super::SceneRenderer;
use crate::{
    NavigationCommand, NavigationSettings, NavigationSnapshot, geometry,
    navigation::NavigationScene,
};

const MARKER_VERTICES: usize = 6;
const GUIDES_PER_UNIT: usize = 2;

pub(super) struct BoardView {
    pub bounds: [[f32; 2]; 2],
    pub baked_terrain: bool,
    units: HashSet<EntityId>,
    obstacles: HashSet<EntityId>,
    hostiles: HashSet<EntityId>,
    hero: Option<EntityId>,
    objective: Option<EntityId>,
}

impl BoardView {
    pub fn new(settings: &NavigationSettings, entities: &HashMap<EntityId, String>) -> Self {
        let handles = |ids: &[String]| {
            entities
                .iter()
                .filter(|(_, id)| ids.contains(id))
                .map(|(&handle, _)| handle)
                .collect()
        };
        let find = |id: &str| {
            entities
                .iter()
                .find_map(|(&handle, name)| (name == id).then_some(handle))
        };
        let mut hostiles = HashSet::new();
        let mut hero = None;
        let mut objective = None;
        if let Some(lane) = &settings.lane {
            hostiles.extend(lane.enemies.iter().filter_map(|unit| find(&unit.unit)));
            hero = find(&lane.hero);
            objective = find(&lane.objective);
        }
        Self {
            bounds: settings.effective_grid().world_bounds(),
            baked_terrain: settings.bake.is_some(),
            units: handles(&settings.units),
            obstacles: handles(&settings.obstacles),
            hostiles,
            hero,
            objective,
        }
    }

    pub fn cube_colors(&self, entity: EntityId) -> &'static [[f32; 4]; 6] {
        const UNIT: [[f32; 4]; 6] = geometry::face_shades([0.18, 0.57, 0.91]);
        const OBSTACLE: [[f32; 4]; 6] = geometry::face_shades([0.42, 0.23, 0.10]);
        const NEUTRAL: [[f32; 4]; 6] = geometry::face_shades([0.055, 0.085, 0.12]);
        const HERO: [[f32; 4]; 6] = geometry::face_shades([0.06, 0.85, 0.64]);
        const HOSTILE: [[f32; 4]; 6] = geometry::face_shades([0.85, 0.16, 0.13]);
        const OBJECTIVE: [[f32; 4]; 6] = geometry::face_shades([0.92, 0.57, 0.12]);

        if self.hero == Some(entity) {
            &HERO
        } else if self.objective == Some(entity) {
            &OBJECTIVE
        } else if self.hostiles.contains(&entity) {
            &HOSTILE
        } else if self.units.contains(&entity) {
            &UNIT
        } else if self.obstacles.contains(&entity) {
            &OBSTACLE
        } else {
            &NEUTRAL
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NavigationPointer {
    Select {
        #[serde(default)]
        additive: bool,
    },
    Move {
        #[serde(default)]
        queued: bool,
    },
    ToggleBlocker,
}

pub(in crate::presenter) fn append_guides(
    board: &NavigationScene,
    clip: Mat4,
    vertices: &mut Vec<Vertex>,
) {
    board.guide(|start, end, selected| {
        let start = Vec3::from_array(start);
        let end = Vec3::from_array(end);
        let color = if selected {
            [0.045, 0.9, 0.64, 1.0]
        } else {
            [0.10, 0.33, 0.60, 1.0]
        };
        let corners = if let Some(side) = Vec3::Y.cross(end - start).try_normalize() {
            let width = side * 0.024;
            [start - width, start + width, end + width, end - width]
        } else {
            let width = 0.36;
            [
                start + Vec3::new(-width, 0.0, 0.0),
                start + Vec3::new(0.0, 0.0, width),
                start + Vec3::new(width, 0.0, 0.0),
                start + Vec3::new(0.0, 0.0, -width),
            ]
        };
        for index in [0, 1, 2, 0, 2, 3] {
            vertices.push(Vertex {
                clip_position: (clip * corners[index].extend(1.0)).to_array(),
                color,
                ..Default::default()
            });
        }
    });
    board.blocker_guides(|corners| {
        for index in [0, 1, 3, 3, 1, 2] {
            vertices.push(Vertex {
                clip_position: (clip * Vec3::from_array(corners[index]).extend(1.0)).to_array(),
                color: [0.85, 0.075, 0.05, 1.0],
                ..Default::default()
            });
        }
    });
}

pub(crate) fn guide_budget(unit_count: usize) -> usize {
    unit_count * GUIDES_PER_UNIT * MARKER_VERTICES
}

pub(crate) const BLOCKER_GUIDE_BUDGET: usize =
    crate::navigation::MAX_DYNAMIC_BLOCKERS * MARKER_VERTICES;

impl SceneRenderer {
    pub fn has_navigation(&self) -> bool {
        self.navigation.is_some()
    }

    pub fn has_baked_navigation(&self) -> bool {
        self.navigation
            .as_deref()
            .is_some_and(NavigationScene::uses_terrain)
    }

    pub fn navigation_snapshot(&self) -> Option<NavigationSnapshot> {
        self.navigation.as_ref().map(|board| board.snapshot())
    }

    pub fn navigation_command(&mut self, command: NavigationCommand) -> Result<()> {
        zeph_profile::scope!("Navigation command");
        ensure!(self.navigation_input_allowed(), "The game menu owns input");
        let (board, runtime) = self
            .navigation
            .as_mut()
            .zip(self.runtime.as_mut())
            .context("The scene has no navigation runtime")?;
        board.command(command, runtime)
    }

    pub fn navigation_pointer(
        &mut self,
        extent: Extent,
        cursor: [f64; 2],
        intent: NavigationPointer,
    ) -> Result<()> {
        self.navigation_pointer_hit(extent, cursor, intent)
            .map(|_| ())
    }

    pub fn navigation_pointer_hit(
        &mut self,
        extent: Extent,
        cursor: [f64; 2],
        intent: NavigationPointer,
    ) -> Result<[f32; 2]> {
        ensure!(self.navigation_input_allowed(), "The game menu owns input");
        let point = if self.has_baked_navigation() {
            self.terrain_hit(extent, cursor).map(|[x, _, z]| [x, z])
        } else {
            self.board_projection
                .filter(|view| view.extent() == extent)
                .and_then(|view| view.ground(cursor))
        }
        .context("The pointer does not intersect the navigation board view")?;
        self.navigation_world_input(point, intent)?;
        Ok(point)
    }

    pub(crate) fn navigation_world_input(
        &mut self,
        point: [f32; 2],
        intent: NavigationPointer,
    ) -> Result<()> {
        ensure!(self.navigation_input_allowed(), "The game menu owns input");
        ensure!(
            point.iter().all(|coordinate| coordinate.is_finite()),
            "invalid navigation point"
        );
        let (board, runtime) = self
            .navigation
            .as_mut()
            .zip(self.runtime.as_mut())
            .context("The scene has no navigation runtime")?;
        match intent {
            NavigationPointer::Select { additive } => {
                board.select_pointer(point, additive, runtime)
            }
            NavigationPointer::Move { queued } => board.move_pointer(point, queued, runtime),
            NavigationPointer::ToggleBlocker => board.toggle_blocker(point),
        }
    }

    fn navigation_input_allowed(&self) -> bool {
        !self
            .menu()
            .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
    }

    pub(in crate::presenter) fn step_navigation(&mut self, actions: &PlayerActions) -> Result<()> {
        if let Some((board, runtime)) = self.navigation.as_mut().zip(self.runtime.as_mut()) {
            zeph_profile::scope!("Navigation fixed step");
            if board.step_lane(
                runtime,
                actions.pressed(Action::Reset),
                actions.pressed(Action::Ability),
            )? {
                return Ok(());
            }
            if actions.pressed(Action::Confirm) {
                board.command(NavigationCommand::SelectAll, runtime)?;
            }
            if actions.pressed(Action::Reset) {
                board.command(NavigationCommand::Cancel, runtime)?;
            }
            board.step(runtime)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use super::*;
    use crate::{NavigationCell, Project};

    #[test]
    fn rendered_navigation_pixels_select_and_order_the_board() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::load(&path)?;
        let mut renderer =
            SceneRenderer::new(&project, project.scene_index(Some("navigation-course"))?)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        renderer.frame(&project, extent, Duration::ZERO)?;
        let view = renderer
            .board_projection
            .context("missing rendered board view")?;
        let select = view
            .project([-5.5, 0.25, -3.5])
            .context("unit outside view")?;
        renderer.navigation_pointer(
            extent,
            select,
            NavigationPointer::Select { additive: false },
        )?;
        let destination = view
            .project([4.5, 0.0, 1.5])
            .context("destination outside view")?;
        renderer.navigation_pointer(
            extent,
            destination,
            NavigationPointer::Move { queued: false },
        )?;
        let board = renderer
            .navigation_snapshot()
            .context("missing board runtime")?;
        assert_eq!(board.selected, 1);
        assert_eq!(board.accepted_moves, 1);
        assert!(board.units[0].selected);
        assert_eq!(
            board.units[0].destination,
            Some(NavigationCell { x: 12, z: 7 })
        );

        renderer.invalidate_pick_frame();
        assert!(
            renderer
                .navigation_pointer(
                    extent,
                    select,
                    NavigationPointer::Select { additive: false }
                )
                .is_err()
        );
        Ok(())
    }
}
