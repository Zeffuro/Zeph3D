pub mod ui_widgets {
    #[link(wasm_import_module = "zeph_ui_v1")]
    unsafe extern "C" {
        fn read_visible(name: *const u8, len: usize) -> i32;
        fn read_enabled(name: *const u8, len: usize) -> i32;
        fn write_visible(name: *const u8, len: usize, value: i32);
        fn write_enabled(name: *const u8, len: usize, value: i32);
        fn event_count() -> i32;
        fn read_event_name(index: usize, out: *mut u8, capacity: usize) -> i32;
    }

    fn read(value: i32) -> Option<bool> {
        match value {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn visible(name: &str) -> Option<bool> {
        read(unsafe { read_visible(name.as_ptr(), name.len()) })
    }

    pub fn enabled(name: &str) -> Option<bool> {
        read(unsafe { read_enabled(name.as_ptr(), name.len()) })
    }

    pub fn set_visible(name: &str, value: bool) {
        unsafe { write_visible(name.as_ptr(), name.len(), i32::from(value)) }
    }

    pub fn set_enabled(name: &str, value: bool) {
        unsafe { write_enabled(name.as_ptr(), name.len(), i32::from(value)) }
    }

    pub fn activation_count() -> usize {
        unsafe { event_count() as usize }
    }

    pub fn activation_name(index: usize, buffer: &mut [u8]) -> Option<&str> {
        let len = unsafe { read_event_name(index, buffer.as_mut_ptr(), buffer.len()) };
        core::str::from_utf8(buffer.get(..usize::try_from(len).ok()?)?).ok()
    }
}
