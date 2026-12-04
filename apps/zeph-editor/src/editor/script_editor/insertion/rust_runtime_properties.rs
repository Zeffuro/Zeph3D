    #[link(wasm_import_module = "zeph_runtime_entities_v1")]
    unsafe extern "C" {
        fn child(entity: u64, index: usize) -> u64;
        fn read_property(entity: u64, key: u32, output: *mut u32) -> u32;
        fn write_property(entity: u64, key: u32, tag: u32, x: u32, y: u32, z: u32) -> u32;
        fn resolve_component_field(
            entity: u64, component: *const u8, component_len: usize,
            field: *const u8, field_len: usize,
        ) -> u32;
        fn read_component_field(
            entity: u64, component: *const u8, component_len: usize,
            field: *const u8, field_len: usize, output: *mut u32,
        ) -> u32;
        fn read_component_text(
            entity: u64, component: *const u8, component_len: usize,
            field: *const u8, field_len: usize, output: *mut u8, capacity: usize,
        ) -> i32;
        fn write_component_field(
            entity: u64, component: *const u8, component_len: usize,
            field: *const u8, field_len: usize, tag: u32, x: u32, y: u32, z: u32,
        ) -> u32;
    }

    const BOOL: u32 = 1;
    const NUMBER: u32 = 2;
    const VECTOR3: u32 = 3;

    #[derive(Clone, Copy)]
    #[repr(u32)]
    enum Field {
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

    impl RuntimeEntity {
        /// Find a live direct child by zero-based index.
        pub fn child(self, index: usize) -> Option<Self> {
            NonZeroU64::new(unsafe { child(self.0.get(), index) }).map(Self)
        }

        pub fn rotation_degrees(self) -> Option<[f32; 3]> {
            self.read_property(Field::RotationDegrees, VECTOR3)
                .map(|words| words.map(f32::from_bits))
        }

        pub fn scale(self) -> Option<[f32; 3]> {
            self.read_property(Field::Scale, VECTOR3)
                .map(|words| words.map(f32::from_bits))
        }

        pub fn outline_enabled(self) -> Option<bool> {
            self.read_property(Field::OutlineEnabled, BOOL).map(|[value, ..]| value != 0)
        }

        pub fn outline_width(self) -> Option<f32> {
            self.read_property(Field::OutlineWidth, NUMBER).map(|[value, ..]| f32::from_bits(value))
        }

        pub fn set_outline_width(self, value: f32) -> bool {
            self.write_property(Field::OutlineWidth, NUMBER, value.to_bits())
        }

        pub fn outline_color(self, channel: ColorChannel) -> Option<f32> {
            self.read_property(channel.field(), NUMBER).map(|[value, ..]| f32::from_bits(value))
        }

        pub fn set_outline_color(self, channel: ColorChannel, value: f32) -> bool {
            self.write_property(channel.field(), NUMBER, value.to_bits())
        }

        pub fn outline_pixelated(self) -> Option<bool> {
            self.read_property(Field::OutlinePixelated, BOOL).map(|[value, ..]| value != 0)
        }

        pub fn set_outline_pixelated(self, value: bool) -> bool {
            self.write_property(Field::OutlinePixelated, BOOL, u32::from(value))
        }

        pub fn outline_on_hover(self) -> Option<bool> {
            self.read_property(Field::OutlineOnHover, BOOL).map(|[value, ..]| value != 0)
        }

        pub fn set_outline_on_hover(self, value: bool) -> bool {
            self.write_property(Field::OutlineOnHover, BOOL, u32::from(value))
        }

        pub fn field<'a>(self, component: &'a str, field: &'a str) -> Option<ComponentField<'a>> {
            let present = unsafe {
                resolve_component_field(
                    self.0.get(), component.as_ptr(), component.len(), field.as_ptr(), field.len(),
                )
            };
            (present == 1).then_some(ComponentField { entity: self, component, field })
        }

        fn read_property(self, key: Field, tag: u32) -> Option<[u32; 3]> {
            let mut words = [0; 3];
            (unsafe { read_property(self.0.get(), key as u32, words.as_mut_ptr()) } == tag)
                .then_some(words)
        }

        fn write_property(self, key: Field, tag: u32, word: u32) -> bool {
            unsafe { write_property(self.0.get(), key as u32, tag, word, 0, 0) == 1 }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct ComponentField<'a> {
        entity: RuntimeEntity,
        component: &'a str,
        field: &'a str,
    }

    impl ComponentField<'_> {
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

        /// Read live text. Returns None if unavailable or if the buffer is too small.
        pub fn text(self, buffer: &mut [u8]) -> Option<&str> {
            let len = unsafe {
                read_component_text(
                    self.entity.0.get(), self.component.as_ptr(), self.component.len(),
                    self.field.as_ptr(), self.field.len(), buffer.as_mut_ptr(), buffer.len(),
                )
            };
            let len = usize::try_from(len).ok()?;
            core::str::from_utf8(buffer.get(..len)?).ok()
        }

        fn read(self, tag: u32) -> Option<[u32; 3]> {
            let mut words = [0; 3];
            let status = unsafe {
                read_component_field(
                    self.entity.0.get(), self.component.as_ptr(), self.component.len(),
                    self.field.as_ptr(), self.field.len(), words.as_mut_ptr(),
                )
            };
            (status == tag).then_some(words)
        }

        fn write(self, tag: u32, [x, y, z]: [u32; 3]) -> bool {
            unsafe {
                write_component_field(
                    self.entity.0.get(), self.component.as_ptr(), self.component.len(),
                    self.field.as_ptr(), self.field.len(), tag, x, y, z,
                ) == 1
            }
        }
    }

    #[link(wasm_import_module = "zeph_runtime_entities_v1")]
    unsafe extern "C" {
        fn has_component(entity: u64, component: *const u8, component_len: usize) -> u32;
    }

    impl RuntimeEntity {
        pub fn component(self, id: &str) -> Option<RuntimeComponent<'_>> {
            let present = unsafe { has_component(self.0.get(), id.as_ptr(), id.len()) };
            (present == 1).then_some(RuntimeComponent { entity: self, id })
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct RuntimeComponent<'a> {
        entity: RuntimeEntity,
        id: &'a str,
    }

    impl<'a> RuntimeComponent<'a> {
        pub fn field(self, field: &'a str) -> Option<ComponentField<'a>> {
            self.entity.field(self.id, field)
        }
    }

    impl RuntimeEntity {
        /// Stage local translation. Returns false if the Transform cannot be moved.
        pub fn set_translation(self, value: [f32; 3]) -> bool {
            const TRANSLATION: u32 = 1;
            self.write_transform(TRANSLATION, value)
        }

        /// Stage local rotation in XYZ degrees.
        pub fn set_rotation_degrees(self, value: [f32; 3]) -> bool {
            self.write_transform(Field::RotationDegrees as u32, value)
        }

        /// Stage local scale while preserving each axis's sign.
        pub fn set_scale(self, value: [f32; 3]) -> bool {
            self.write_transform(Field::Scale as u32, value)
        }

        fn write_transform(self, field: u32, value: [f32; 3]) -> bool {
            let [x, y, z] = value.map(f32::to_bits);
            unsafe { write_property(self.0.get(), field, VECTOR3, x, y, z) == 1 }
        }
    }
