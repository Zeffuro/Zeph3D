pub mod outline {
    #[link(wasm_import_module = "zeph_outline_v1")]
    unsafe extern "C" {
        fn read(output: *mut u32) -> u32;
        fn write(flags: u32, width: f32, red: f32, green: f32, blue: f32) -> u32;
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Style {
        pub enabled: bool,
        pub width: f32,
        pub color: [f32; 3],
        pub pixelated: bool,
        pub on_hover: bool,
    }

    pub fn get() -> Option<Style> {
        let mut words = [0; 5];
        if unsafe { read(words.as_mut_ptr()) } == 0 {
            return None;
        }
        let [flags, width, red, green, blue] = words;
        Some(Style {
            enabled: flags & 1 != 0,
            width: f32::from_bits(width),
            color: [red, green, blue].map(f32::from_bits),
            pixelated: flags & 2 != 0,
            on_hover: flags & 4 != 0,
        })
    }

    pub fn set(style: Style) -> bool {
        let flags = u32::from(style.enabled)
            | (u32::from(style.pixelated) << 1)
            | (u32::from(style.on_hover) << 2);
        let [red, green, blue] = style.color;
        unsafe { write(flags, style.width, red, green, blue) != 0 }
    }
}
