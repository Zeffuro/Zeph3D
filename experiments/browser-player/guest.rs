use std::cell::Cell;

const STEP_DISTANCE: f32 = 4.0 / 60.0;
const FORWARD: u32 = 1;
const BACK: u32 = 2;
const LEFT: u32 = 4;
const RIGHT: u32 = 8;

#[derive(Clone, Copy)]
struct Game {
    position: [f32; 2],
    spawn: [f32; 2],
    min: [f32; 2],
    max: [f32; 2],
    goal: [f32; 2],
    goal_radius: f32,
    finished: bool,
}

thread_local! {
    static GAME: Cell<Option<Game>> = const { Cell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn setup(
    spawn_x: f32,
    spawn_z: f32,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    goal_x: f32,
    goal_z: f32,
    goal_radius: f32,
) -> u32 {
    let values = [
        spawn_x,
        spawn_z,
        min_x,
        min_z,
        max_x,
        max_z,
        goal_x,
        goal_z,
        goal_radius,
    ];
    if !values.into_iter().all(f32::is_finite)
        || !(min_x < max_x && min_z < max_z && 0.0 < goal_radius)
        || !(min_x..=max_x).contains(&spawn_x)
        || !(min_z..=max_z).contains(&spawn_z)
        || !(min_x..=max_x).contains(&goal_x)
        || !(min_z..=max_z).contains(&goal_z)
    {
        return 0;
    }
    GAME.set(Some(Game {
        position: [spawn_x, spawn_z],
        spawn: [spawn_x, spawn_z],
        min: [min_x, min_z],
        max: [max_x, max_z],
        goal: [goal_x, goal_z],
        goal_radius,
        finished: false,
    }));
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn restart() {
    if let Some(mut game) = GAME.get() {
        game.position = game.spawn;
        game.finished = false;
        GAME.set(Some(game));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn step(keys: u32, yaw: f32) -> u32 {
    let Some(mut game) = GAME.get() else { return 0 };
    if game.finished || !yaw.is_finite() {
        return u32::from(game.finished);
    }
    let axis = |positive, negative| i8::from(keys & positive != 0) - i8::from(keys & negative != 0);
    let forward = f32::from(axis(FORWARD, BACK));
    let strafe = f32::from(axis(RIGHT, LEFT));
    let distance = if forward != 0.0 && strafe != 0.0 {
        STEP_DISTANCE * std::f32::consts::FRAC_1_SQRT_2
    } else {
        STEP_DISTANCE
    };
    let (sin, cos) = yaw.sin_cos();
    game.position[0] = (game.position[0] + (forward * sin + strafe * cos) * distance)
        .clamp(game.min[0], game.max[0]);
    game.position[1] = (game.position[1] + (-forward * cos + strafe * sin) * distance)
        .clamp(game.min[1], game.max[1]);
    let dx = game.position[0] - game.goal[0];
    let dz = game.position[1] - game.goal[1];
    game.finished = dx * dx + dz * dz <= game.goal_radius * game.goal_radius;
    GAME.set(Some(game));
    u32::from(game.finished)
}

#[unsafe(no_mangle)]
pub extern "C" fn position_x() -> f32 {
    GAME.get().map_or(0.0, |game| game.position[0])
}

#[unsafe(no_mangle)]
pub extern "C" fn position_z() -> f32 {
    GAME.get().map_or(0.0, |game| game.position[1])
}
