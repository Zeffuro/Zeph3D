pub mod input {
    #[link(wasm_import_module = "zeph_input_v1")]
    unsafe extern "C" {
        fn action_state(player: u32, name: *const u8, len: u32) -> u32;
        fn action_strength(player: u32, name: *const u8, len: u32) -> f32;
    }

    pub struct ActionState {
        pub held: bool,
        pub pressed: bool,
        pub released: bool,
    }

    pub fn action(player: u32, name: &str) -> ActionState {
        let bits = unsafe { action_state(player, name.as_ptr(), name.len() as u32) };
        ActionState {
            held: bits & 1 != 0,
            pressed: bits & 2 != 0,
            released: bits & 4 != 0,
        }
    }

    pub fn strength(player: u32, name: &str) -> f32 {
        unsafe { action_strength(player, name.as_ptr(), name.len() as u32) }
    }
}
