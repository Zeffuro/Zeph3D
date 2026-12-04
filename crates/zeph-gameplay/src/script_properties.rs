use std::sync::Arc;

pub const COMPONENT_ID: &str = "zeph/script-properties";
pub const MAX_STRING_CHARS: usize = 256;
pub const MAX_STRING_BYTES: usize = MAX_STRING_CHARS * 4;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f32),
    Bool(bool),
    Integer(i32),
    String(String),
    Vector3([f32; 3]),
    Entity(Option<String>),
    Asset(Option<String>),
    Prefab(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ValueRef<'a> {
    Number(f32),
    Bool(bool),
    Integer(i32),
    String(&'a str),
    Vector3([f32; 3]),
    Entity(Option<&'a str>),
    Asset(Option<&'a str>),
    Prefab(Option<&'a str>),
}

impl Value {
    pub fn as_ref(&self) -> ValueRef<'_> {
        match self {
            Self::Number(value) => ValueRef::Number(*value),
            Self::Bool(value) => ValueRef::Bool(*value),
            Self::Integer(value) => ValueRef::Integer(*value),
            Self::String(value) => ValueRef::String(value),
            Self::Vector3(value) => ValueRef::Vector3(*value),
            Self::Entity(value) => ValueRef::Entity(value.as_deref()),
            Self::Asset(value) => ValueRef::Asset(value.as_deref()),
            Self::Prefab(value) => ValueRef::Prefab(value.as_deref()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    Number(Option<[f32; 2]>),
    Bool,
    Integer(Option<[i32; 2]>),
    String,
    Vector3,
    Entity,
    Asset,
    Prefab,
}

impl Rule {
    pub fn writable(self) -> bool {
        !matches!(self, Self::Entity | Self::Asset | Self::Prefab)
    }

    pub fn accepts(self, value: ValueRef<'_>) -> bool {
        match (self, value) {
            (Self::Number(range), ValueRef::Number(value)) => {
                value.is_finite() && range.is_none_or(|[min, max]| (min..=max).contains(&value))
            }
            (Self::Integer(range), ValueRef::Integer(value)) => {
                range.is_none_or(|[min, max]| (min..=max).contains(&value))
            }
            (Self::String, ValueRef::String(value)) => valid_string(value),
            (Self::Vector3, ValueRef::Vector3(value)) => value.into_iter().all(f32::is_finite),
            (Self::Bool, ValueRef::Bool(_))
            | (Self::Entity, ValueRef::Entity(_))
            | (Self::Asset, ValueRef::Asset(_))
            | (Self::Prefab, ValueRef::Prefab(_)) => true,
            _ => false,
        }
    }
}

pub fn valid_string(value: &str) -> bool {
    value.chars().count() <= MAX_STRING_CHARS && !value.chars().any(char::is_control)
}

pub struct Field {
    pub name: String,
    pub rule: Rule,
}

#[derive(Clone, Copy)]
pub struct Slot(usize);

pub struct Instance {
    fields: Arc<[Field]>,
    values: Vec<Value>,
    staged: Vec<(Slot, Value)>,
    revision: usize,
}

impl Instance {
    pub fn fresh(&self) -> Self {
        Self {
            fields: Arc::clone(&self.fields),
            values: self.values.clone(),
            staged: Vec::new(),
            revision: 0,
        }
    }

    /// Definition-level reference validation takes place when the attachment is built.
    pub fn new(fields: Arc<[Field]>, values: Vec<Value>) -> Result<Self, &'static str> {
        if fields.len() != values.len()
            || fields
                .iter()
                .zip(&values)
                .any(|(field, value)| !field.rule.accepts(value.as_ref()))
        {
            return Err("invalid declared script property initialization");
        }
        Ok(Self {
            fields,
            values,
            staged: Vec::new(),
            revision: 0,
        })
    }

    pub fn slot(&self, name: &str) -> Option<Slot> {
        self.fields
            .iter()
            .position(|field| field.name == name)
            .map(Slot)
    }

    pub fn rule(&self, slot: Slot) -> Rule {
        self.fields[slot.0].rule
    }

    pub fn get(&self, slot: Slot) -> ValueRef<'_> {
        self.staged
            .iter()
            .find_map(|(candidate, value)| (candidate.0 == slot.0).then_some(value))
            .unwrap_or(&self.values[slot.0])
            .as_ref()
    }

    pub fn set(&mut self, slot: Slot, value: Value) -> Result<(), &'static str> {
        let rule = self.rule(slot);
        if !rule.writable() {
            return Err("declared property is read-only");
        }
        if !rule.accepts(value.as_ref()) {
            return Err("value does not match the declared property type or range");
        }
        if let Some((_, staged)) = self
            .staged
            .iter_mut()
            .find(|(candidate, _)| candidate.0 == slot.0)
        {
            *staged = value;
        } else if self.values[slot.0] != value {
            self.staged.push((slot, value));
        }
        Ok(())
    }

    pub fn finish(&mut self, commit: bool) {
        for (slot, staged) in self.staged.drain(..) {
            if commit && self.values[slot.0] != staged {
                self.values[slot.0] = staged;
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }

    pub fn revision(&self) -> usize {
        self.revision
    }

    pub fn fields(&self) -> impl ExactSizeIterator<Item = (&str, ValueRef<'_>)> {
        self.fields
            .iter()
            .zip(&self.values)
            .map(|(field, value)| (field.name.as_str(), value.as_ref()))
    }
}
