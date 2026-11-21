pub const ABI_VERSION: u32 = 1;
pub const MOVE_CAPABILITY: u64 = 1;
pub const MOVE: u32 = 1;
pub const STATUS_OK: i32 = 0;
pub const STATUS_ERROR: i32 = 1;
pub const QUERY_SYMBOL: &[u8] = b"zeph_gameplay_query\0";
pub const MAX_COMMANDS: usize = 32;
pub const MAX_STATE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Command {
    pub entity: u64,
    pub position: [f32; 3],
    pub op: u32,
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Input {
    pub tick: u64,
    pub actor: u64,
}

pub type Create = unsafe extern "C" fn(*mut u64) -> i32;
pub type Destroy = unsafe extern "C" fn(u64);
pub type Step = unsafe extern "C" fn(u64, Input, *mut Command, u32, *mut u32) -> i32;
pub type Save = unsafe extern "C" fn(u64, *mut u8, u32, *mut u32) -> i32;
pub type Restore = unsafe extern "C" fn(u64, *const u8, u32) -> i32;
pub type Query = unsafe extern "C" fn(u32, *mut ApiV1, u32) -> i32;

/// All buffers are host-owned and live only for the call. Create transfers an
/// opaque nonzero handle on success. Destroy releases it in the module. Save
/// observes state without changing it. Step emits commands for host validation.
/// Calls for an instance are serialized but may run on different threads.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct ApiV1 {
    pub version: u32,
    pub size: u32,
    pub capabilities: u64,
    pub create: Option<Create>,
    pub destroy: Option<Destroy>,
    pub step: Option<Step>,
    pub save: Option<Save>,
    pub restore: Option<Restore>,
}

#[cfg(test)]
mod tests {
    use std::mem::{align_of, offset_of, size_of};

    use super::*;

    #[test]
    fn v1_layout_matches_the_c_contract() {
        assert_eq!(size_of::<Input>(), 16);
        assert_eq!(offset_of!(Input, actor), 8);
        assert_eq!(size_of::<Command>(), 24);
        assert_eq!(offset_of!(Command, position), 8);
        assert_eq!(offset_of!(Command, op), 20);
        assert_eq!(offset_of!(ApiV1, size), 4);
        assert_eq!(offset_of!(ApiV1, capabilities), 8);
        let pointer = size_of::<Query>();
        assert_eq!(size_of::<Option<Query>>(), pointer);
        assert_eq!(offset_of!(ApiV1, create), 16);
        assert_eq!(offset_of!(ApiV1, destroy), 16 + pointer);
        assert_eq!(offset_of!(ApiV1, step), 16 + 2 * pointer);
        assert_eq!(offset_of!(ApiV1, save), 16 + 3 * pointer);
        assert_eq!(offset_of!(ApiV1, restore), 16 + 4 * pointer);
        let alignment = align_of::<ApiV1>();
        assert_eq!(
            size_of::<ApiV1>(),
            (16 + 5 * pointer).next_multiple_of(alignment)
        );
    }
}
