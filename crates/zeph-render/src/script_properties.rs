use std::collections::HashSet;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use zeph_asset::AssetId;

use crate::{
    components::{ComponentRecord, ComponentValue, validate_entity_reference_path},
    entity_scene::validate_entity_id,
};

mod prefabs;
mod runtime;

pub(crate) use prefabs::{prefab_references, validate_prefab_references};

pub use zeph_gameplay::script_properties::COMPONENT_ID as RUNTIME_COMPONENT_ID;

const DIRECTIVE: &str = "@property";
pub(crate) const OVERRIDE_PREFIX: &str = "script_property/";
pub(crate) const MAX_PROPERTIES: usize = 32;
pub const MAX_PROPERTY_STRING_CHARS: usize = zeph_gameplay::script_properties::MAX_STRING_CHARS;
const MAX_PACKED_SCHEMA_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptPropertyKind {
    #[default]
    Number,
    Toggle,
    Integer,
    IntegerSlider,
    NumberSlider,
    String,
    Vector3,
    Entity,
    Asset,
    Prefab,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptAssetKind {
    Mesh,
    Texture,
    Animation,
    Environment,
    Font,
    Audio,
}

impl ScriptAssetKind {
    pub const fn namespace(self) -> &'static str {
        match self {
            Self::Mesh => "mesh",
            Self::Texture => "texture",
            Self::Animation => "anim",
            Self::Environment => "environment",
            Self::Font => "font",
            Self::Audio => "audio",
        }
    }

    pub fn of(id: &AssetId) -> Option<Self> {
        let (namespace, _) = id.as_str().split_once('/')?;
        [
            Self::Mesh,
            Self::Texture,
            Self::Animation,
            Self::Environment,
            Self::Font,
            Self::Audio,
        ]
        .into_iter()
        .find(|kind| kind.namespace() == namespace)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, serde::Serialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ScriptValue {
    Integer(i32),
    String(String),
    Vector3([f32; 3]),
    Entity(Option<String>),
    Asset(Option<AssetId>),
    Prefab(Option<String>),
}

#[derive(Debug, Default, PartialEq)]
pub struct ScriptProperties {
    fields: Vec<ScriptProperty>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct ScriptProperty {
    pub name: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub kind: ScriptPropertyKind,
    pub asset_kind: Option<ScriptAssetKind>,
    pub default: ComponentValue,
    pub range: Option<[f32; 2]>,
    pub integer_range: Option<[i32; 2]>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    name: String,
    default: Value,
    label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(rename = "type")]
    kind: Option<ScriptPropertyKind>,
    #[serde(
        default,
        deserialize_with = "present_asset_kind",
        skip_serializing_if = "Option::is_none"
    )]
    asset_kind: Option<ScriptAssetKind>,
    min: Option<Value>,
    max: Option<Value>,
}

fn present_asset_kind<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ScriptAssetKind>, D::Error> {
    ScriptAssetKind::deserialize(deserializer).map(Some)
}

impl ScriptProperties {
    pub fn parse(source: &str) -> Result<Self> {
        let mut long_comment = None;
        Self::parse_header(source, "--", |line| {
            after_long_comments(line, &mut long_comment)
        })
    }

    pub fn parse_rust(source: &str) -> Result<Self> {
        let mut depth = 0;
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let source = if source.starts_with("#!") && !source[2..].trim_start().starts_with('[') {
            &source[source.find('\n').unwrap_or(source.len())..]
        } else {
            source
        };
        Self::parse_header(source, "//", |line| after_rust_comments(line, &mut depth))
    }

    fn parse_header<'a>(
        source: &'a str,
        comment: &str,
        mut after_comments: impl FnMut(&'a str) -> &'a str,
    ) -> Result<Self> {
        let mut fields = Vec::new();
        let mut names = HashSet::new();
        let doc_marker = if comment == "//" { '/' } else { '-' };
        let mut documentation = String::new();
        for (index, line) in source.lines().enumerate() {
            let line = after_comments(line.trim_start());
            if line.is_empty() {
                documentation.clear();
                continue;
            }
            let Some(line) = line.strip_prefix(comment) else {
                break;
            };
            if let Some(text) = line.strip_prefix(doc_marker).filter(|s| s.starts_with(' ')) {
                if !documentation.is_empty() {
                    documentation.push('\n');
                }
                documentation.push_str(text.trim());
                continue;
            }
            let Some(json) = line
                .strip_prefix(DIRECTIVE)
                .filter(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
            else {
                documentation.clear();
                continue;
            };
            let field = (|| {
                ensure!(
                    fields.len() < MAX_PROPERTIES,
                    "expected at most {MAX_PROPERTIES} properties"
                );
                let mut declaration = serde_json::from_str::<Declaration>(json.trim())?;
                if declaration.description.is_none() && !documentation.trim().is_empty() {
                    declaration.description = Some(
                        documentation
                            .chars()
                            .filter(|c| !c.is_control() || *c == '\n')
                            .take(512)
                            .collect(),
                    );
                }
                let field = ScriptProperty::from_declaration(declaration)?;
                ensure!(
                    names.insert(field.name.clone()),
                    "duplicate property {:?}",
                    field.name
                );
                Ok::<_, anyhow::Error>(field)
            })()
            .with_context(|| format!("Script properties, line {}", index + 1))?;
            fields.push(field);
            documentation.clear();
        }
        Ok(Self { fields })
    }

    pub fn fields(&self) -> &[ScriptProperty] {
        &self.fields
    }

    pub fn encode_rust(&self) -> Result<Vec<u8>> {
        let declarations: Vec<_> = self
            .fields
            .iter()
            .map(ScriptProperty::declaration)
            .collect();
        let bytes = serde_json::to_vec(&declarations)?;
        ensure!(
            bytes.len() <= MAX_PACKED_SCHEMA_BYTES,
            "Rust property schema is too large"
        );
        Ok(bytes)
    }

    pub fn decode_rust(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_PACKED_SCHEMA_BYTES,
            "Rust property schema is too large"
        );
        let declarations: Vec<Declaration> = serde_json::from_slice(bytes)?;
        ensure!(
            declarations.len() <= MAX_PROPERTIES,
            "expected at most {MAX_PROPERTIES} properties"
        );
        let mut names = HashSet::new();
        let mut fields = Vec::with_capacity(declarations.len());
        for declaration in declarations {
            let field = ScriptProperty::from_declaration(declaration)?;
            ensure!(
                names.insert(field.name.clone()),
                "duplicate property {:?}",
                field.name
            );
            fields.push(field);
        }
        Ok(Self { fields })
    }
}

fn after_rust_comments<'a>(mut line: &'a str, depth: &mut usize) -> &'a str {
    loop {
        if *depth == 0 {
            let Some(body) = line.strip_prefix("/*") else {
                return line;
            };
            *depth = 1;
            line = body;
        }
        let Some((index, token)) = line.match_indices(['/', '*']).find(|&(index, token)| {
            let next = line.as_bytes().get(index + 1);
            (token == "/" && next == Some(&b'*')) || (token == "*" && next == Some(&b'/'))
        }) else {
            return "";
        };
        line = &line[index + 2..];
        if token == "/" {
            *depth += 1;
        } else {
            *depth -= 1;
            if *depth == 0 {
                line = line.trim_start();
            }
        }
    }
}

fn after_long_comments<'a>(mut line: &'a str, end: &mut Option<String>) -> &'a str {
    if let Some(delimiter) = end.as_deref() {
        let Some((_, rest)) = line.split_once(delimiter) else {
            return "";
        };
        *end = None;
        line = rest.trim_start();
    }
    while let Some(opening) = line.strip_prefix("--[") {
        let width = opening.bytes().take_while(|&byte| byte == b'=').count();
        let Some(body) = opening[width..].strip_prefix('[') else {
            break;
        };
        let delimiter = format!("]{}]", &opening[..width]);
        let Some((_, rest)) = body.split_once(&delimiter) else {
            *end = Some(delimiter);
            return "";
        };
        line = rest.trim_start();
    }
    line
}

impl ScriptProperty {
    fn declaration(&self) -> Declaration {
        let default = match &self.default {
            ComponentValue::Bool(value) => json!(value),
            ComponentValue::Number(value) => json!(value),
            ComponentValue::Script(ScriptValue::Integer(value)) => json!(value),
            ComponentValue::Script(ScriptValue::String(value)) => json!(value),
            ComponentValue::Script(ScriptValue::Vector3(value)) => json!(value),
            ComponentValue::Script(ScriptValue::Entity(value)) => json!(value),
            ComponentValue::Script(ScriptValue::Asset(value)) => json!(value),
            ComponentValue::Script(ScriptValue::Prefab(value)) => json!(value),
            _ => unreachable!("checked script property type"),
        };
        let bounds = self
            .range
            .map(|range| range.map(|bound| json!(bound)))
            .or_else(|| {
                self.integer_range
                    .map(|range| range.map(|bound| json!(bound)))
            });
        let [min, max] = bounds.map_or([None, None], |range| range.map(Some));
        Declaration {
            name: self.name.clone(),
            default,
            label: Some(self.label.clone()),
            description: self.description.clone(),
            kind: Some(self.kind),
            asset_kind: self.asset_kind,
            min,
            max,
        }
    }

    fn from_declaration(declaration: Declaration) -> Result<Self> {
        let Declaration {
            name,
            default,
            label,
            description,
            kind,
            asset_kind,
            min,
            max,
        } = declaration;
        validate_name(&name)?;
        if let Some(text) = &description {
            ensure!(
                !text.trim().is_empty()
                    && text.chars().count() <= 512
                    && !text.chars().any(|c| c.is_control() && c != '\n'),
                "property description must contain 1 to 512 characters of text"
            );
        }
        let label = label.unwrap_or_else(|| name.replace('_', " "));
        ensure!(
            label == label.trim()
                && !label.is_empty()
                && label.chars().count() <= 64
                && !label.chars().any(char::is_control),
            "property label must contain 1 to 64 visible characters"
        );
        let kind = kind.unwrap_or(if default.is_boolean() {
            ScriptPropertyKind::Toggle
        } else {
            ScriptPropertyKind::Number
        });
        use ScriptPropertyKind::*;
        ensure!(
            kind == Asset || asset_kind.is_none(),
            "only asset properties have an asset_kind"
        );
        let default = match kind {
            Number | NumberSlider => ComponentValue::Number(number(&default)?),
            Toggle => ComponentValue::Bool(default.as_bool().context("expected a boolean")?),
            Integer | IntegerSlider => {
                ComponentValue::Script(ScriptValue::Integer(integer(&default)?))
            }
            String => ComponentValue::Script(ScriptValue::String(
                default.as_str().context("expected a string")?.to_owned(),
            )),
            Vector3 => {
                let Some([x, y, z]) = default.as_array().map(Vec::as_slice) else {
                    bail!("expected a vector with three numbers");
                };
                ComponentValue::Script(ScriptValue::Vector3([number(x)?, number(y)?, number(z)?]))
            }
            Entity => {
                ensure!(default.is_null(), "entity property defaults must be null");
                ComponentValue::Script(ScriptValue::Entity(None))
            }
            Asset => {
                ensure!(asset_kind.is_some(), "asset properties need an asset_kind");
                ensure!(default.is_null(), "asset property defaults must be null");
                ComponentValue::Script(ScriptValue::Asset(None))
            }
            Prefab => {
                ensure!(default.is_null(), "prefab property defaults must be null");
                ComponentValue::Script(ScriptValue::Prefab(None))
            }
        };
        let range = match kind {
            Number | NumberSlider => bounds(
                &min,
                &max,
                number,
                -f32::MAX,
                f32::MAX,
                kind == NumberSlider,
            )?,
            _ => None,
        };
        let integer_range = match kind {
            Integer | IntegerSlider => bounds(
                &min,
                &max,
                integer,
                i32::MIN,
                i32::MAX,
                kind == IntegerSlider,
            )?,
            _ => None,
        };
        ensure!(
            matches!(kind, Number | NumberSlider | Integer | IntegerSlider)
                || (min.is_none() && max.is_none()),
            "only numeric properties have bounds"
        );
        let field = Self {
            name,
            label,
            description,
            kind,
            asset_kind,
            default,
            range,
            integer_range,
        };
        ensure!(
            field.accepts(&field.default),
            "property default is outside its bounds"
        );
        Ok(field)
    }

    pub fn accepts(&self, value: &ComponentValue) -> bool {
        match (&self.default, value) {
            (ComponentValue::Bool(_), ComponentValue::Bool(_)) => true,
            (ComponentValue::Number(_), ComponentValue::Number(number)) => {
                number.is_finite()
                    && self
                        .range
                        .is_none_or(|[min, max]| (min..=max).contains(number))
            }
            (
                ComponentValue::Script(ScriptValue::Integer(_)),
                ComponentValue::Script(ScriptValue::Integer(number)),
            ) => self
                .integer_range
                .is_none_or(|[min, max]| (min..=max).contains(number)),
            (
                ComponentValue::Script(ScriptValue::String(_)),
                ComponentValue::Script(ScriptValue::String(value)),
            ) => valid_string(value),
            (
                ComponentValue::Script(ScriptValue::Vector3(_)),
                ComponentValue::Script(ScriptValue::Vector3(value)),
            ) => value.iter().all(|component| component.is_finite()),
            (
                ComponentValue::Script(ScriptValue::Entity(_)),
                ComponentValue::Script(ScriptValue::Entity(value)),
            ) => value
                .as_deref()
                .is_none_or(|id| validate_entity_reference_path(id).is_ok()),
            (
                ComponentValue::Script(ScriptValue::Asset(_)),
                ComponentValue::Script(ScriptValue::Asset(value)),
            ) => self.asset_kind.is_some_and(|kind| {
                value
                    .as_ref()
                    .is_none_or(|id| ScriptAssetKind::of(id) == Some(kind))
            }),
            (
                ComponentValue::Script(ScriptValue::Prefab(_)),
                ComponentValue::Script(ScriptValue::Prefab(value)),
            ) => value
                .as_deref()
                .is_none_or(|id| validate_entity_id(id).is_ok()),
            _ => false,
        }
    }

    pub fn decode_override(&self, raw: &Value) -> Option<ComponentValue> {
        decode_value(raw).ok().filter(|value| self.accepts(value))
    }

    pub fn value(&self, source: &AssetId, record: &ComponentRecord) -> ComponentValue {
        record
            .fields()
            .get(&override_key(source, &self.name))
            .and_then(|raw| self.decode_override(raw))
            .unwrap_or_else(|| self.default.clone())
    }
}

fn bounds<T: PartialOrd + Copy>(
    min: &Option<Value>,
    max: &Option<Value>,
    parse: impl Fn(&Value) -> Result<T>,
    lowest: T,
    highest: T,
    slider: bool,
) -> Result<Option<[T; 2]>> {
    ensure!(
        !slider || (min.is_some() && max.is_some()),
        "sliders need a minimum and maximum"
    );
    if min.is_none() && max.is_none() {
        return Ok(None);
    }
    let min = min.as_ref().map(&parse).transpose()?.unwrap_or(lowest);
    let max = max.as_ref().map(parse).transpose()?.unwrap_or(highest);
    ensure!(
        min <= max && (!slider || min < max),
        "property bounds must be ordered"
    );
    Ok(Some([min, max]))
}

pub fn override_key(source: &AssetId, name: &str) -> String {
    format!("{OVERRIDE_PREFIX}{source}/{name}")
}

pub fn split_override_key(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix(OVERRIDE_PREFIX)?.rsplit_once('/')
}

pub(crate) fn validate_override_key(key: &str, namespace: &str) -> Result<()> {
    let (source, name) = split_override_key(key).context("invalid script property override key")?;
    let source = AssetId::parse(source)?;
    ensure!(
        source
            .as_str()
            .split_once('/')
            .is_some_and(|(prefix, _)| prefix == namespace),
        "property override must use the {namespace} namespace"
    );
    validate_name(name)
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        name.len() <= 32
            && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && name
                .bytes()
                .all(|byte| { byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' }),
        "property name must begin with a lowercase ASCII letter and use up to 32 letters, digits or underscores"
    );
    Ok(())
}

pub(crate) fn decode_value(value: &Value) -> Result<ComponentValue> {
    if let Some(boolean) = value.as_bool() {
        return Ok(ComponentValue::Bool(boolean));
    }
    if value.is_number() {
        return Ok(ComponentValue::Number(number(value)?));
    }
    if value.is_object() {
        ensure!(
            value.get("value").is_some(),
            "expected a script property value field"
        );
        let value: ScriptValue = serde_json::from_value(value.clone())?;
        match &value {
            ScriptValue::String(value) => ensure!(
                valid_string(value),
                "property string must have at most {MAX_PROPERTY_STRING_CHARS} characters and no control characters"
            ),
            ScriptValue::Vector3(value) => ensure!(
                value.iter().all(|component| component.is_finite()),
                "property vector must be finite"
            ),
            ScriptValue::Entity(Some(id)) => validate_entity_reference_path(id)?,
            ScriptValue::Asset(Some(id)) => ensure!(
                ScriptAssetKind::of(id).is_some(),
                "unsupported script property asset ID {id}"
            ),
            ScriptValue::Prefab(Some(id)) => {
                validate_entity_id(id).with_context(|| format!("invalid prefab ID {id:?}"))?;
            }
            _ => {}
        }
        return Ok(ComponentValue::Script(value));
    }
    bail!("expected a script property value")
}

fn number(value: &Value) -> Result<f32> {
    // JSON can round a packed open bound one f64 step past f32::MAX.
    value
        .as_f64()
        .filter(|value| value.abs() <= f64::from(f32::MAX).next_up())
        .map(|value| value as f32)
        .context("expected a finite number in the f32 range")
}

fn integer(value: &Value) -> Result<i32> {
    value
        .as_i64()
        .and_then(|number| i32::try_from(number).ok())
        .context("expected a 32-bit integer")
}

fn valid_string(value: &str) -> bool {
    zeph_gameplay::script_properties::valid_string(value)
}

#[cfg(test)]
mod tests;
