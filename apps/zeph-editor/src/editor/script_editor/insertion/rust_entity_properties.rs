pub mod entity_properties {
    #[link(wasm_import_module = "zeph_entity_properties_v1")]
    unsafe extern "C" {
        fn read(
            component: *const u8,
            component_len: usize,
            field: *const u8,
            field_len: usize,
            output: *mut u32,
        ) -> u32;
        fn write(
            component: *const u8,
            component_len: usize,
            field: *const u8,
            field_len: usize,
            tag: u32,
            x: u32,
            y: u32,
            z: u32,
        ) -> u32;
    }

    #[link(wasm_import_module = "zeph_properties_v1")]
    unsafe extern "C" {
        fn property_string(field: *const u8, len: usize, output: *mut u8, capacity: usize) -> u32;
        fn property_entity(field: *const u8, len: usize, output: *mut u8, capacity: usize) -> u32;
        fn property_asset(field: *const u8, len: usize, output: *mut u8, capacity: usize) -> u32;
        fn property_prefab(field: *const u8, len: usize, output: *mut u8, capacity: usize) -> u32;
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Value {
        Bool(bool),
        Number(f32),
        Vector3([f32; 3]),
        Integer(i32),
    }

    pub fn get(component: &str, field: &str) -> Option<Value> {
        let mut words = [0; 3];
        let tag = unsafe {
            read(
                component.as_ptr(),
                component.len(),
                field.as_ptr(),
                field.len(),
                words.as_mut_ptr(),
            )
        };
        match tag {
            1 => Some(Value::Bool(words[0] != 0)),
            2 => Some(Value::Number(f32::from_bits(words[0]))),
            3 => Some(Value::Vector3(words.map(f32::from_bits))),
            4 => Some(Value::Integer(words[0] as i32)),
            _ => None,
        }
    }

    pub fn set(component: &str, field: &str, value: Value) -> bool {
        let (tag, [x, y, z]) = match value {
            Value::Bool(value) => (1, [u32::from(value), 0, 0]),
            Value::Number(value) => (2, [value.to_bits(), 0, 0]),
            Value::Vector3(value) => (3, value.map(f32::to_bits)),
            Value::Integer(value) => (4, [value as u32, 0, 0]),
        };
        unsafe {
            write(
                component.as_ptr(),
                component.len(),
                field.as_ptr(),
                field.len(),
                tag,
                x,
                y,
                z,
            ) != 0
        }
    }

    pub const TEXT_CAPACITY: usize = 1024;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Text<'a> {
        String(&'a str),
        Entity(Option<&'a str>),
        Asset(Option<&'a str>),
        Prefab(Option<&'a str>),
    }

    pub fn get_text<'a>(component: &str, field: &str, output: &'a mut [u8]) -> Option<Text<'a>> {
        let mut words = [0; 3];
        let tag = unsafe {
            read(
                component.as_ptr(),
                component.len(),
                field.as_ptr(),
                field.len(),
                words.as_mut_ptr(),
            )
        };
        let copy: unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> u32 = match tag {
            5 => property_string,
            6 => property_entity,
            7 => property_asset,
            8 => property_prefab,
            _ => return None,
        };
        let len = words[0] as usize;
        if len > output.len() {
            return None;
        }
        let text = if words[1] == 0 {
            None
        } else {
            if len != 0 {
                let written = unsafe {
                    copy(
                        field.as_ptr(),
                        field.len(),
                        output.as_mut_ptr(),
                        output.len(),
                    )
                };
                if written as usize != len {
                    return None;
                }
            }
            Some(core::str::from_utf8(&output[..len]).ok()?)
        };
        match tag {
            5 => text.map(Text::String),
            6 => Some(Text::Entity(text)),
            7 => Some(Text::Asset(text)),
            8 => Some(Text::Prefab(text)),
            _ => None,
        }
    }

    pub fn set_text(component: &str, field: &str, value: &str) -> bool {
        unsafe {
            write(
                component.as_ptr(),
                component.len(),
                field.as_ptr(),
                field.len(),
                5,
                value.as_ptr() as u32,
                value.len() as u32,
                0,
            ) != 0
        }
    }
}
