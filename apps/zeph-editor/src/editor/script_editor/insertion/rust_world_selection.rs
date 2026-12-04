    pub mod world_selection {
        use super::{NonZeroU64, RuntimeEntity};

        #[link(wasm_import_module = "zeph_world_selection_v1")]
        unsafe extern "C" {
            #[link_name = "focused"]
            fn read_focused() -> u64;
            #[link_name = "activated"]
            fn read_activated() -> u64;
        }

        pub fn focused() -> Option<RuntimeEntity> {
            NonZeroU64::new(unsafe { read_focused() }).map(RuntimeEntity)
        }

        pub fn activated() -> Option<RuntimeEntity> {
            NonZeroU64::new(unsafe { read_activated() }).map(RuntimeEntity)
        }
    }
