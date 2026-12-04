    pub mod prefab_spawn {
        use super::{NonZeroU64, RuntimeEntity};

        #[link(wasm_import_module = "zeph_prefab_spawn_v1")]
        unsafe extern "C" {
            #[link_name = "spawn"]
            fn host_spawn(id: *const u8, len: u32, x: f32, y: f32, z: f32, token: *mut u64) -> i32;
            #[link_name = "despawn"]
            fn host_despawn(token: u64) -> u32;
        }

        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum SpawnError {
            Unavailable,
            UnknownPrefab,
            InvalidPosition,
            Capacity,
        }

        /// Queue an assigned prefab at a world position. The returned root becomes live after this fixed update.
        pub fn spawn(id: &str, [x, y, z]: [f32; 3]) -> Result<RuntimeEntity, SpawnError> {
            if !(1..=64).contains(&id.len()) {
                return Err(SpawnError::UnknownPrefab);
            }
            let mut token = 0;
            match unsafe { host_spawn(id.as_ptr(), id.len() as u32, x, y, z, &mut token) } {
                1 => NonZeroU64::new(u64::from_le(token)).map(RuntimeEntity).ok_or(SpawnError::Unavailable),
                -2 => Err(SpawnError::UnknownPrefab),
                -3 => Err(SpawnError::InvalidPosition),
                -4 => Err(SpawnError::Capacity),
                _ => Err(SpawnError::Unavailable),
            }
        }

        /// Remove an instance previously spawned by this attachment.
        pub fn despawn(entity: RuntimeEntity) -> bool {
            unsafe { host_despawn(entity.0.get()) == 1 }
        }
    }
