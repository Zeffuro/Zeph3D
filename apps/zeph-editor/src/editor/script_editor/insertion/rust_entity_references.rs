pub mod entities {
    use core::num::NonZeroU32;

    #[link(wasm_import_module = "zeph_entity_refs_v1")]
    unsafe extern "C" {
        fn resolve(field: *const u8, len: usize) -> u32;
        fn read(handle: u32, key: u32, output: *mut u32) -> u32;
        fn write(handle: u32, key: u32, tag: u32, x: u32, y: u32, z: u32) -> u32;
    }

    const BOOL: u32 = 1;
    const NUMBER: u32 = 2;
    const VECTOR3: u32 = 3;

    #[derive(Clone, Copy)]
    #[repr(u32)]
    enum Field {
        Translation = 1,
        RotationDegrees = 2,
        Scale = 3,
        OutlineEnabled = 4,
        OutlineWidth = 5,
        OutlineRed = 6,
        OutlineGreen = 7,
        OutlineBlue = 8,
        OutlinePixelated = 9,
        OutlineOnHover = 10,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum ColorChannel {
        Red,
        Green,
        Blue,
    }

    impl ColorChannel {
        fn field(self) -> Field {
            match self {
                Self::Red => Field::OutlineRed,
                Self::Green => Field::OutlineGreen,
                Self::Blue => Field::OutlineBlue,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Entity(NonZeroU32);

    pub fn get(field: &str) -> Option<Entity> {
        let handle = unsafe { resolve(field.as_ptr(), field.len()) };
        NonZeroU32::new(handle).map(Entity)
    }

    impl Entity {
        pub fn translation(self) -> Option<[f32; 3]> {
            self.vector(Field::Translation)
        }

        pub fn set_translation(self, value: [f32; 3]) -> bool {
            self.set_vector(Field::Translation, value)
        }

        pub fn rotation_degrees(self) -> Option<[f32; 3]> {
            self.vector(Field::RotationDegrees)
        }

        pub fn set_rotation_degrees(self, value: [f32; 3]) -> bool {
            self.set_vector(Field::RotationDegrees, value)
        }

        pub fn scale(self) -> Option<[f32; 3]> {
            self.vector(Field::Scale)
        }

        pub fn set_scale(self, value: [f32; 3]) -> bool {
            self.set_vector(Field::Scale, value)
        }

        pub fn outline_enabled(self) -> Option<bool> {
            self.flag(Field::OutlineEnabled)
        }

        pub fn set_outline_enabled(self, value: bool) -> bool {
            self.set_flag(Field::OutlineEnabled, value)
        }

        pub fn outline_width(self) -> Option<f32> {
            self.number(Field::OutlineWidth)
        }

        pub fn set_outline_width(self, value: f32) -> bool {
            self.set_number(Field::OutlineWidth, value)
        }

        pub fn outline_color(self, channel: ColorChannel) -> Option<f32> {
            self.number(channel.field())
        }

        pub fn set_outline_color(self, channel: ColorChannel, value: f32) -> bool {
            self.set_number(channel.field(), value)
        }

        pub fn outline_pixelated(self) -> Option<bool> {
            self.flag(Field::OutlinePixelated)
        }

        pub fn set_outline_pixelated(self, value: bool) -> bool {
            self.set_flag(Field::OutlinePixelated, value)
        }

        pub fn outline_on_hover(self) -> Option<bool> {
            self.flag(Field::OutlineOnHover)
        }

        pub fn set_outline_on_hover(self, value: bool) -> bool {
            self.set_flag(Field::OutlineOnHover, value)
        }

        fn flag(self, field: Field) -> Option<bool> {
            self.read(field, BOOL).map(|[value, ..]| value != 0)
        }

        fn number(self, field: Field) -> Option<f32> {
            self.read(field, NUMBER)
                .map(|[value, ..]| f32::from_bits(value))
        }

        fn vector(self, field: Field) -> Option<[f32; 3]> {
            self.read(field, VECTOR3)
                .map(|words| words.map(f32::from_bits))
        }

        fn set_flag(self, field: Field, value: bool) -> bool {
            self.write(field, BOOL, [u32::from(value), 0, 0])
        }

        fn set_number(self, field: Field, value: f32) -> bool {
            self.write(field, NUMBER, [value.to_bits(), 0, 0])
        }

        fn set_vector(self, field: Field, value: [f32; 3]) -> bool {
            self.write(field, VECTOR3, value.map(f32::to_bits))
        }

        fn read(self, field: Field, tag: u32) -> Option<[u32; 3]> {
            let mut words = [0; 3];
            (unsafe { read(self.0.get(), field as u32, words.as_mut_ptr()) } == tag)
                .then_some(words)
        }

        fn write(self, field: Field, tag: u32, [x, y, z]: [u32; 3]) -> bool {
            unsafe { write(self.0.get(), field as u32, tag, x, y, z) != 0 }
        }
    }

    #[link(wasm_import_module = "zeph_entity_refs_v1")]
    unsafe extern "C" {
        fn resolve_native(
            handle: u32,
            component: *const u8,
            component_len: usize,
            field: *const u8,
            field_len: usize,
        ) -> u32;
        fn read_native(token: u32, output: *mut u32) -> u32;
        fn write_native(token: u32, tag: u32, x: u32, y: u32, z: u32) -> u32;
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct ComponentField(NonZeroU32);

    impl Entity {
        pub fn field(self, component: &str, field: &str) -> Option<ComponentField> {
            let token = unsafe {
                resolve_native(
                    self.0.get(),
                    component.as_ptr(),
                    component.len(),
                    field.as_ptr(),
                    field.len(),
                )
            };
            NonZeroU32::new(token).map(ComponentField)
        }
    }

    impl ComponentField {
        pub fn boolean(self) -> Option<bool> {
            self.read(BOOL).map(|[value, ..]| value != 0)
        }

        pub fn set_bool(self, value: bool) -> bool {
            self.write(BOOL, [u32::from(value), 0, 0])
        }

        pub fn number(self) -> Option<f32> {
            self.read(NUMBER).map(|[value, ..]| f32::from_bits(value))
        }

        pub fn set_number(self, value: f32) -> bool {
            self.write(NUMBER, [value.to_bits(), 0, 0])
        }

        pub fn vector3(self) -> Option<[f32; 3]> {
            self.read(VECTOR3).map(|words| words.map(f32::from_bits))
        }

        pub fn set_vector3(self, value: [f32; 3]) -> bool {
            self.write(VECTOR3, value.map(f32::to_bits))
        }

        fn read(self, tag: u32) -> Option<[u32; 3]> {
            let mut words = [0; 3];
            (unsafe { read_native(self.0.get(), words.as_mut_ptr()) } == tag).then_some(words)
        }

        fn write(self, tag: u32, [x, y, z]: [u32; 3]) -> bool {
            unsafe { write_native(self.0.get(), tag, x, y, z) != 0 }
        }
    }

    #[link(wasm_import_module = "zeph_entity_refs_v1")]
    unsafe extern "C" {
        fn read_native_text(token: u32, output: *mut u8, capacity: usize) -> i32;
    }

    impl ComponentField {
        /// Read a live text field into a buffer provided by the caller.
        /// Returns `None` when the field is unavailable or the buffer is too small.
        pub fn text(self, buffer: &mut [u8]) -> Option<&str> {
            let len = unsafe { read_native_text(self.0.get(), buffer.as_mut_ptr(), buffer.len()) };
            let len = usize::try_from(len).ok()?;
            core::str::from_utf8(buffer.get(..len)?).ok()
        }
    }
}
