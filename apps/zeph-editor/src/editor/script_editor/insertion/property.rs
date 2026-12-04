use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Map, Value, json};
use zeph_render::script_properties::{MAX_PROPERTY_STRING_CHARS, ScriptAssetKind};

use crate::editor::assets::BrowserKind;

use super::PropertyKind::{
    self, Asset, Entity, Integer, IntegerSlider, Number, NumberSlider, Prefab, String as Text,
    Toggle, Vector3,
};

const TYPES: [(PropertyKind, &str); 10] = [
    (Number, "Number"),
    (Toggle, "Toggle"),
    (Integer, "Integer"),
    (IntegerSlider, "Integer Slider"),
    (NumberSlider, "Number Slider"),
    (Text, "String"),
    (Vector3, "Vector3"),
    (Entity, "Entity"),
    (Asset, "Asset"),
    (Prefab, "Prefab"),
];

const ASSET_KINDS: [ScriptAssetKind; 6] = [
    ScriptAssetKind::Mesh,
    ScriptAssetKind::Texture,
    ScriptAssetKind::Animation,
    ScriptAssetKind::Environment,
    ScriptAssetKind::Font,
    ScriptAssetKind::Audio,
];

pub(super) struct Property {
    pub(super) name: String,
    pub(super) label: String,
    description: String,
    pub(super) kind: PropertyKind,
    pub(super) asset_kind: ScriptAssetKind,
    pub(super) number: String,
    pub(super) minimum: String,
    pub(super) maximum: String,
    pub(super) text: String,
    pub(super) vector: [String; 3],
    pub(super) enabled: bool,
}

impl Default for Property {
    fn default() -> Self {
        Self {
            name: Default::default(),
            label: Default::default(),
            description: Default::default(),
            kind: Number,
            asset_kind: ScriptAssetKind::Mesh,
            number: "1".into(),
            minimum: Default::default(),
            maximum: Default::default(),
            text: Default::default(),
            vector: ["0".into(), "0".into(), "0".into()],
            enabled: false,
        }
    }
}

impl Property {
    pub(super) fn declaration(&self, rust: bool) -> Result<String> {
        let mut fields = Map::new();
        fields.insert("name".into(), json!(self.name.trim()));
        fields.insert("type".into(), json!(self.kind));
        if self.kind == Asset {
            fields.insert("asset_kind".into(), json!(self.asset_kind));
        }
        if !self.label.trim().is_empty() {
            fields.insert("label".into(), json!(self.label.trim()));
        }
        if !self.description.trim().is_empty() {
            fields.insert("description".into(), json!(self.description.trim()));
        }
        let default = match self.kind {
            Toggle => json!(self.enabled),
            Text => json!(self.text),
            Entity | Asset | Prefab => Value::Null,
            Vector3 => json!([
                number(&self.vector[0], "Default X")?,
                number(&self.vector[1], "Default Y")?,
                number(&self.vector[2], "Default Z")?,
            ]),
            Integer | IntegerSlider => json!(integer(&self.number, "Default")?),
            Number | NumberSlider => json!(number(&self.number, "Default")?),
        };
        for (key, text, label) in [
            ("min", &self.minimum, "Minimum"),
            ("max", &self.maximum, "Maximum"),
        ] {
            let bound = match self.kind {
                IntegerSlider => json!(integer(text, label)?),
                NumberSlider => json!(number(text, label)?),
                Number if !text.trim().is_empty() => json!(number(text, label)?),
                _ => continue,
            };
            fields.insert(key.into(), bound);
        }
        fields.insert("default".into(), default);
        let marker = if rust { "//" } else { "--" };
        Ok(format!("{marker}@property {}", Value::Object(fields)))
    }

    fn type_label(&self) -> &'static str {
        TYPES
            .into_iter()
            .find_map(|(kind, label)| (kind == self.kind).then_some(label))
            .expect("all property types")
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, rust: bool) {
        egui::Grid::new("script-property-form")
            .num_columns(2)
            .show(ui, |ui| {
                field(ui, "Name", &mut self.name, "travel_rate", 32);
                field(ui, "Label", &mut self.label, "Travel rate", 64);
                field(
                    ui,
                    "Description",
                    &mut self.description,
                    "Shown on hover",
                    512,
                );
                ui.label("Type");
                egui::ComboBox::from_id_salt("property-type")
                    .selected_text(self.type_label())
                    .show_ui(ui, |ui| {
                        for (kind, label) in TYPES {
                            ui.selectable_value(&mut self.kind, kind, label);
                        }
                    });
                ui.end_row();
                if self.kind == Asset {
                    let label = ui.label("Asset kind");
                    egui::ComboBox::from_id_salt("property-asset-kind")
                        .selected_text(BrowserKind::from(self.asset_kind).label())
                        .show_ui(ui, |ui| {
                            for kind in ASSET_KINDS {
                                ui.selectable_value(
                                    &mut self.asset_kind,
                                    kind,
                                    BrowserKind::from(kind).label(),
                                );
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    ui.end_row();
                }
                match self.kind {
                    Entity | Asset | Prefab => {
                        ui.label("Default");
                        ui.weak("Unset");
                        ui.end_row();
                    }
                    Toggle => {
                        ui.label("Default");
                        ui.checkbox(&mut self.enabled, "On");
                        ui.end_row();
                    }
                    Text => field(
                        ui,
                        "Default",
                        &mut self.text,
                        "Text",
                        MAX_PROPERTY_STRING_CHARS,
                    ),
                    Vector3 => {
                        for (axis, value) in ["Default X", "Default Y", "Default Z"]
                            .into_iter()
                            .zip(&mut self.vector)
                        {
                            field(ui, axis, value, "0", 32);
                        }
                    }
                    _ => field(ui, "Default", &mut self.number, "1", 32),
                }
                if matches!(self.kind, Number | NumberSlider | IntegerSlider) {
                    let hint = if self.kind == Number {
                        "Optional"
                    } else {
                        "Required"
                    };
                    field(ui, "Minimum", &mut self.minimum, hint, 32);
                    field(ui, "Maximum", &mut self.maximum, hint, 32);
                }
            });
        if rust {
            let getter = match self.kind {
                Number | NumberSlider => "property_f32",
                Toggle => "property_bool",
                Integer | IntegerSlider => "property_i32",
                Text => "property_string",
                Vector3 => "property_vec3",
                Entity => "property_entity",
                Asset => "property_asset",
                Prefab => "property_prefab",
            };
            ui.label(format!("Build to expose this property in the Inspector. Read it during update with {getter} from zeph_properties_v1."));
        } else {
            ui.label("Saved properties appear in the Inspector and arrive in the fourth argument of the entity callback.");
        }
    }
}

fn field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str, length: usize) {
    let label = ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .char_limit(length)
            .desired_width(168.0),
    )
    .labelled_by(label.id);
    ui.end_row();
}

fn number(source: &str, field: &str) -> Result<f64> {
    let value = source
        .trim()
        .parse::<f64>()
        .with_context(|| format!("{field} must be a number"))?;
    ensure!(
        value.is_finite() && value.abs() <= f64::from(f32::MAX),
        "{field} must be a finite 32-bit number"
    );
    Ok(value)
}

fn integer(source: &str, field: &str) -> Result<i32> {
    source
        .trim()
        .parse()
        .with_context(|| format!("{field} must be a 32-bit integer"))
}
