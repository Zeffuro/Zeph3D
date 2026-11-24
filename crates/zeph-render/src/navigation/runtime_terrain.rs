use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use glam::DVec2;
use zeph_gameplay::navigation::Cell;

use crate::{EntityScene, TerrainSettings};

use super::{NavigationScene, NavigationSettings};

pub(crate) const MAX_DYNAMIC_BLOCKERS: usize = 8;

pub(super) struct TerrainNavigation {
    surface: TerrainSettings,
    static_blocked: BTreeSet<Cell>,
    pub dynamic: BTreeSet<Cell>,
}

impl TerrainNavigation {
    pub fn from_settings(settings: &NavigationSettings, scene: &EntityScene) -> Option<Self> {
        let baked = settings.bake.as_ref()?.data.as_ref()?;
        Some(Self {
            surface: scene.terrain.as_ref()?.clone(),
            static_blocked: baked.blocked.iter().copied().collect(),
            dynamic: BTreeSet::new(),
        })
    }

    pub fn height(&self, position: DVec2) -> Result<f32> {
        self.surface
            .surface_height(position.as_vec2().to_array())
            .context("navigation position is outside baked terrain")
    }
}

impl NavigationScene {
    pub fn uses_terrain(&self) -> bool {
        self.terrain.is_some()
    }

    pub(super) fn set_cell_blocked(&mut self, cell: Cell, blocked: bool) -> Result<()> {
        let terrain = self
            .terrain
            .as_mut()
            .context("Dynamic blockers require baked terrain")?;
        ensure!(
            self.grid.contains(cell),
            "Dynamic blocker is outside the navigation grid"
        );
        ensure!(
            !terrain.static_blocked.contains(&cell),
            "This cell is blocked by the bake. Change the source and rebuild it"
        );
        if terrain.dynamic.contains(&cell) == blocked {
            return Ok(());
        }
        if blocked {
            ensure!(
                terrain.dynamic.len() < MAX_DYNAMIC_BLOCKERS,
                "Dynamic blocker limit reached"
            );
            let reserved = if let Some(crowd) = &self.crowd {
                crowd.is_claimed(cell)
            } else {
                self.units.iter().any(|unit| {
                    unit.cell == cell
                        || self.settings.cell(unit.position.as_vec2().to_array()) == Some(cell)
                        || unit.position != self.settings.center(unit.cell)
                            && unit.next_cell() == Some(cell)
                })
            };
            ensure!(
                !reserved,
                "A navigation unit occupies or is entering this cell"
            );
            terrain.dynamic.insert(cell);
            for (index, unit) in self.units.iter_mut().enumerate() {
                if unit.orders.orders().any(|(_, route)| route.contains(&cell)) {
                    unit.cancel();
                    unit.returning_to_cell = unit.position != self.settings.center(unit.cell);
                    if let Some(crowd) = &mut self.crowd {
                        crowd.cancel(index, unit);
                    }
                }
            }
        } else {
            terrain.dynamic.remove(&cell);
        }
        self.grid.set_blocked(cell, blocked)?;
        Ok(())
    }

    pub fn toggle_blocker(&mut self, world: [f32; 2]) -> Result<()> {
        let cell = self
            .settings
            .cell(world)
            .context("The pointer is outside the navigation grid")?;
        let exists = self
            .terrain
            .as_ref()
            .is_some_and(|terrain| terrain.dynamic.contains(&cell));
        self.set_cell_blocked(cell, !exists)
    }

    pub fn blocker_guides(&self, mut visit: impl FnMut([[f32; 3]; 4])) {
        let Some(terrain) = &self.terrain else { return };
        let size = f64::from(self.settings.cell_size) * 0.41;
        for &cell in &terrain.dynamic {
            let center = self.settings.center(cell);
            let corners = [[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]].map(|xy| {
                let point = center + DVec2::from_array(xy) * size;
                let height = terrain
                    .height(point)
                    .expect("blocker marker fits in its cell");
                [point.x as f32, height + 0.07, point.y as f32]
            });
            visit(corners);
        }
    }
}
