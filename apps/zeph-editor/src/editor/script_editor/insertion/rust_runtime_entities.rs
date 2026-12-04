pub mod runtime_entities {
    use core::{fmt, mem::size_of_val, num::NonZeroU64};

    #[link(wasm_import_module = "zeph_runtime_entities_v1")]
    unsafe extern "C" {
        #[link_name = "cast_ray_3d"]
        fn cast(
            ox: f32,
            oy: f32,
            oz: f32,
            dx: f32,
            dy: f32,
            dz: f32,
            distance: f32,
            mask: u32,
            flags: u32,
            output: *mut u32,
            output_bytes: usize,
        ) -> i32;
        fn translation(entity: u64, output: *mut u32, output_bytes: usize) -> u32;
        fn set_outline_enabled(entity: u64, enabled: u32) -> u32;
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct RayQuery3d {
        pub origin: [f32; 3],
        pub direction: [f32; 3],
        pub distance: f32,
        pub mask: u32,
        pub include_sensors: bool,
        pub exclude_self: bool,
    }

    impl RayQuery3d {
        pub const fn new(origin: [f32; 3], direction: [f32; 3], distance: f32) -> Self {
            Self {
                origin,
                direction,
                distance,
                mask: u32::MAX,
                include_sensors: false,
                exclude_self: true,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct RayHit3d {
        pub entity: Option<RuntimeEntity>,
        pub position: [f32; 3],
        pub normal: [f32; 3],
        pub distance: f32,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum RayError {
        Unavailable,
        InvalidQuery,
    }

    impl fmt::Display for RayError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(match self {
                Self::Unavailable => "scene ray queries are unavailable",
                Self::InvalidQuery => "invalid 3D ray",
            })
        }
    }

    impl core::error::Error for RayError {}

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    pub struct RuntimeEntity(NonZeroU64);

    impl RuntimeEntity {
        pub fn translation(self) -> Option<[f32; 3]> {
            let mut xyz = [0; 3];
            let status = unsafe { translation(self.0.get(), xyz.as_mut_ptr(), size_of_val(&xyz)) };
            (status == 1).then(|| xyz.map(f32::from_bits))
        }

        pub fn set_outline_enabled(self, enabled: bool) -> bool {
            unsafe { set_outline_enabled(self.0.get(), u32::from(enabled)) == 1 }
        }
    }

    pub fn cast_ray_3d(ray: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        let [ox, oy, oz] = ray.origin;
        let [dx, dy, dz] = ray.direction;
        let flags = u32::from(ray.include_sensors) | (u32::from(ray.exclude_self) << 1);
        let mut words = [0; 10];
        let status = unsafe {
            cast(
                ox,
                oy,
                oz,
                dx,
                dy,
                dz,
                ray.distance,
                ray.mask,
                flags,
                words.as_mut_ptr(),
                size_of_val(&words),
            )
        };
        match (status, words) {
            (0, _) => Ok(None),
            (1, [1, low, high, px, py, pz, nx, ny, nz, distance]) => {
                let token = u64::from(low) | (u64::from(high) << 32);
                Ok(Some(RayHit3d {
                    entity: NonZeroU64::new(token).map(RuntimeEntity),
                    position: [px, py, pz].map(f32::from_bits),
                    normal: [nx, ny, nz].map(f32::from_bits),
                    distance: f32::from_bits(distance),
                }))
            }
            (-2, _) => Err(RayError::InvalidQuery),
            _ => Err(RayError::Unavailable),
        }
    }
}
