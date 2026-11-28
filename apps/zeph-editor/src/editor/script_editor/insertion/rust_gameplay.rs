pub mod gameplay {
    #[link(wasm_import_module = "zeph_gameplay_v1")]
    unsafe extern "C" {
        fn read_integer(name: *const u8, len: usize) -> i64;
        fn read_number(name: *const u8, len: usize) -> f64;
        fn read_toggle(name: *const u8, len: usize) -> i32;
        fn read_text(name: *const u8, len: usize, out: *mut u8, capacity: usize) -> i32;
        fn read_items(name: *const u8, len: usize, out: *mut u8, capacity: usize) -> i32;
        fn write_integer(name: *const u8, len: usize, value: i32);
        fn write_number(name: *const u8, len: usize, value: f64);
        fn write_toggle(name: *const u8, len: usize, value: i32);
        fn write_text(name: *const u8, len: usize, value: *const u8, value_len: usize);
        fn write_items(name: *const u8, len: usize, json: *const u8, json_len: usize);
    }

    pub fn integer(name: &str) -> Option<i32> {
        i32::try_from(unsafe { read_integer(name.as_ptr(), name.len()) }).ok()
    }

    pub fn number(name: &str) -> Option<f64> {
        let value = unsafe { read_number(name.as_ptr(), name.len()) };
        value.is_finite().then_some(value)
    }

    pub fn toggle(name: &str) -> Option<bool> {
        match unsafe { read_toggle(name.as_ptr(), name.len()) } {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// A 64-byte buffer fits any scene Text value.
    pub fn text<'a>(name: &str, buffer: &'a mut [u8]) -> Option<&'a str> {
        let len =
            unsafe { read_text(name.as_ptr(), name.len(), buffer.as_mut_ptr(), buffer.len()) };
        core::str::from_utf8(buffer.get(..usize::try_from(len).ok()?)?).ok()
    }

    pub fn set_integer(name: &str, value: i32) {
        unsafe { write_integer(name.as_ptr(), name.len(), value) }
    }

    pub fn items_json_len(name: &str) -> Option<usize> {
        let len = unsafe { read_items(name.as_ptr(), name.len(), core::ptr::null_mut(), 0) };
        usize::try_from(len).ok()
    }

    pub fn items_json<'a>(name: &str, buffer: &'a mut [u8]) -> Option<&'a str> {
        let len =
            unsafe { read_items(name.as_ptr(), name.len(), buffer.as_mut_ptr(), buffer.len()) };
        core::str::from_utf8(buffer.get(..usize::try_from(len).ok()?)?).ok()
    }

    pub fn set_number(name: &str, value: f64) {
        unsafe { write_number(name.as_ptr(), name.len(), value) }
    }

    pub fn set_toggle(name: &str, value: bool) {
        unsafe { write_toggle(name.as_ptr(), name.len(), i32::from(value)) }
    }

    pub fn set_text(name: &str, value: &str) {
        unsafe { write_text(name.as_ptr(), name.len(), value.as_ptr(), value.len()) }
    }

    pub fn set_items_json(name: &str, value: &str) {
        unsafe { write_items(name.as_ptr(), name.len(), value.as_ptr(), value.len()) }
    }
}
