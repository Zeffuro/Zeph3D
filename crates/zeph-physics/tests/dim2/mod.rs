use glam::Vec2 as Vector;
use zeph_physics::{
    BodyDesc2d as BodyDesc, BodyState2d as BodyState, PhysicsWorld2d as World, Shape2d as Shape,
};

fn xy(x: f32, y: f32) -> Vector {
    Vector::new(x, y)
}

fn quarter_turn() -> f32 {
    std::f32::consts::FRAC_PI_2
}

#[path = "../shared/cases.rs"]
mod cases;
