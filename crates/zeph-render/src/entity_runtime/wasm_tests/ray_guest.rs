#![no_std]

include!(
    "../../../../../apps/zeph-editor/src/editor/script_editor/insertion/rust_runtime_entities.rs"
);

#[link(wasm_import_module = "zeph_v1")]
unsafe extern "C" {
    fn actor_at(index: i32) -> i32;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    trap()
}

fn trap() -> ! {
    core::arch::wasm32::unreachable()
}

fn check(condition: bool) {
    if !condition {
        trap();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn abi_version() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn update(tick: u64) {
    use runtime_entities::{RayQuery3d, cast_ray_3d};

    let ray = RayQuery3d::new([0.0, 0.0, 4.0], [0.0, 0.0, -1.0], 8.0);
    let Ok(Some(hit)) = cast_ray_3d(ray) else {
        trap();
    };
    let Some(entity) = hit.entity else {
        trap();
    };
    check((hit.distance - 3.0).abs() < 1e-5 && hit.normal == [0.0, 0.0, 1.0]);
    check(entity.translation() == Some([-2.0, 0.0, 0.0]));
    check(entity.set_outline_enabled(tick == 1));
    if tick == 2 {
        unsafe { actor_at(-1) };
    }
}
