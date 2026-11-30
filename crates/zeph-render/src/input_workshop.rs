use glam::{Mat4, Vec2, Vec3};
use zeph_input::{Action, PlayerActions};
use zeph_rhi::Vertex;

use crate::geometry;

const TRAVEL_PER_TICK: f32 = 0.045;
const LIMIT: f32 = 2.2;
const GRID_RADIUS: i32 = 2;
const GRID_SIDE: usize = (2 * GRID_RADIUS + 1) as usize;
pub(super) const VERTICES: usize =
    GRID_SIDE * GRID_SIDE * geometry::QUAD_VERTICES + geometry::CUBE_VERTICES;

#[derive(Default)]
pub(super) struct Workshop {
    position: Vec2,
}

impl Workshop {
    pub fn position(&self) -> [f32; 2] {
        self.position.to_array()
    }

    pub fn step(&mut self, actions: &PlayerActions) {
        if actions.pressed(Action::Reset) {
            self.position = Vec2::ZERO;
            return;
        }
        let intent = Vec2::from_array(actions.movement());
        self.position = (self.position + intent.clamp_length_max(1.0) * TRAVEL_PER_TICK)
            .clamp(Vec2::splat(-LIMIT), Vec2::splat(LIMIT));
    }

    pub fn append(&self, clip: Mat4, vertices: &mut Vec<Vertex>) {
        let tile = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
            * Mat4::from_scale(Vec3::splat(0.48));
        for z in -GRID_RADIUS..=GRID_RADIUS {
            for x in -GRID_RADIUS..=GRID_RADIUS {
                let center = Vec3::new(x as f32, 0.0, z as f32);
                let model = Mat4::from_translation(center) * tile;
                let first = vertices.len();
                geometry::quad(clip * model, vertices);
                let color = match (x, z) {
                    (0, 0) => [0.19, 0.38, 0.39, 1.0],
                    _ if (x + z) % 2 == 0 => [0.16, 0.22, 0.29, 1.0],
                    _ => [0.11, 0.16, 0.22, 1.0],
                };
                for vertex in &mut vertices[first..] {
                    vertex.color = color;
                }
            }
        }
        let actor = Mat4::from_translation(Vec3::new(self.position.x, 0.32, self.position.y))
            * Mat4::from_scale(Vec3::splat(0.32));
        geometry::cube(clip * actor, vertices);
    }
}
