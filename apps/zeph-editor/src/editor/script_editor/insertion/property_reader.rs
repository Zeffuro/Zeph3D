use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::script_properties::{ScriptProperties, ScriptProperty};

use super::{Language, PropertyKind};

pub(super) fn pick(ui: &mut egui::Ui, source: &str, name: &mut String) -> Result<String> {
    let properties = ScriptProperties::parse_rust(source)?;
    let fields = properties.fields();
    let first = fields
        .first()
        .context("Insert an Inspector property first.")?;
    if !fields.iter().any(|field| field.name == *name) {
        name.clone_from(&first.name);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Property");
        egui::ComboBox::from_id_salt("rust-property-reader")
            .selected_text(name.as_str())
            .show_ui(ui, |ui| {
                for field in fields {
                    if ui
                        .selectable_label(field.name == *name, &field.name)
                        .on_hover_text(field.description.as_deref().unwrap_or(&field.label))
                        .clicked()
                    {
                        name.clone_from(&field.name);
                    }
                }
            });
    });
    ui.weak("Call this helper during fixed update.");
    snippet(source, find(fields, name)?)
}

pub(super) fn proposal(source: &str, name: &str) -> Result<String> {
    let properties = ScriptProperties::parse_rust(source)?;
    snippet(source, find(properties.fields(), name)?)
}

fn find<'a>(fields: &'a [ScriptProperty], name: &str) -> Result<&'a ScriptProperty> {
    fields
        .iter()
        .find(|field| field.name == name)
        .context("Choose a declared property.")
}

fn snippet(source: &str, field: &ScriptProperty) -> Result<String> {
    let function = format!("read_{}", field.name);
    ensure!(
        !Language::has_rust_declaration(source, &function),
        "{function} already exists."
    );
    let (params, result, import, body) = match field.kind {
        PropertyKind::Number | PropertyKind::NumberSlider => (
            "",
            "f32",
            "fn property_f32(name: *const u8, name_len: u32) -> f32;",
            "unsafe { property_f32(NAME.as_ptr(), NAME.len() as u32) }",
        ),
        PropertyKind::Toggle => (
            "",
            "bool",
            "fn property_bool(name: *const u8, name_len: u32) -> i32;",
            "unsafe { property_bool(NAME.as_ptr(), NAME.len() as u32) != 0 }",
        ),
        PropertyKind::Integer | PropertyKind::IntegerSlider => (
            "",
            "i32",
            "fn property_i32(name: *const u8, name_len: u32) -> i32;",
            "unsafe { property_i32(NAME.as_ptr(), NAME.len() as u32) }",
        ),
        PropertyKind::String => (
            "buffer: &mut [u8; 1024]",
            "Option<&str>",
            "fn property_string(name: *const u8, name_len: u32, out: *mut u8, capacity: u32) -> u32;",
            concat!(
                "let len = unsafe {\n",
                "        property_string(NAME.as_ptr(), NAME.len() as u32, buffer.as_mut_ptr(), buffer.len() as u32)\n",
                "    };\n",
                "    core::str::from_utf8(buffer.get(..len as usize)?).ok()",
            ),
        ),
        PropertyKind::Entity => (
            "buffer: &mut [u8; 64]",
            "Option<&str>",
            "fn property_entity(name: *const u8, name_len: u32, out: *mut u8, capacity: u32) -> u32;",
            concat!(
                "let len = unsafe {\n",
                "        property_entity(NAME.as_ptr(), NAME.len() as u32, buffer.as_mut_ptr(), buffer.len() as u32)\n",
                "    };\n",
                "    if len == 0 {\n",
                "        return None;\n",
                "    }\n",
                "    core::str::from_utf8(buffer.get(..len as usize)?).ok()",
            ),
        ),
        PropertyKind::Asset => (
            "buffer: &mut [u8; 255]",
            "Option<&str>",
            "fn property_asset(name: *const u8, name_len: u32, out: *mut u8, capacity: u32) -> u32;",
            concat!(
                "let len = unsafe {\n",
                "        property_asset(NAME.as_ptr(), NAME.len() as u32, buffer.as_mut_ptr(), buffer.len() as u32)\n",
                "    };\n",
                "    if len == 0 {\n",
                "        return None;\n",
                "    }\n",
                "    core::str::from_utf8(buffer.get(..len as usize)?).ok()",
            ),
        ),
        PropertyKind::Prefab => (
            "buffer: &mut [u8; 64]",
            "Option<&str>",
            "fn property_prefab(name: *const u8, name_len: u32, out: *mut u8, capacity: u32) -> u32;",
            concat!(
                "let len = unsafe {\n",
                "        property_prefab(NAME.as_ptr(), NAME.len() as u32, buffer.as_mut_ptr(), buffer.len() as u32)\n",
                "    };\n",
                "    if len == 0 {\n",
                "        return None;\n",
                "    }\n",
                "    core::str::from_utf8(buffer.get(..len as usize)?).ok()",
            ),
        ),
        PropertyKind::Vector3 => (
            "",
            "[f32; 3]",
            "fn property_vec3(name: *const u8, name_len: u32, axis: u32) -> f32;",
            "core::array::from_fn(|axis| unsafe { property_vec3(NAME.as_ptr(), NAME.len() as u32, axis as u32) })",
        ),
    };
    Ok(format!(
        "fn {function}({params}) -> {result} {{\n    \
         #[link(wasm_import_module = \"zeph_properties_v1\")]\n    \
         unsafe extern \"C\" {{\n        {import}\n    }}\n    \
         const NAME: &[u8] = b\"{}\";\n    {body}\n}}\n",
        field.name
    ))
}
