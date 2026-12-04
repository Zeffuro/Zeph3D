use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::{Deserialize, Serialize};

use super::PropertyValue;

pub const ANIMATION_COMPONENT_ID: &str = "zeph/animation-state-machine";
pub const ANIMATION_STATE_FIELD: &str = "state";
pub const MAX_ANIMATION_INPUTS: usize = 32;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AnimationInputValue {
    Toggle(bool),
    Number(f32),
}

impl AnimationInputValue {
    pub fn type_label(self) -> &'static str {
        match self {
            Self::Toggle(_) => "Toggle",
            Self::Number(_) => "Number",
        }
    }

    pub fn is_valid(self) -> bool {
        match self {
            Self::Toggle(_) => true,
            Self::Number(value) => value.is_finite(),
        }
    }

    pub fn property(self) -> PropertyValue {
        match self {
            Self::Toggle(value) => PropertyValue::Bool(value),
            Self::Number(value) => PropertyValue::Number(value),
        }
    }

    pub fn apply(self, value: PropertyValue) -> Result<Self, &'static str> {
        match (self, value) {
            (Self::Toggle(_), PropertyValue::Bool(value)) => Ok(Self::Toggle(value)),
            (Self::Number(_), PropertyValue::Number(value)) if value.is_finite() => {
                Ok(Self::Number(value))
            }
            _ => Err("invalid value for animation input"),
        }
    }
}

#[derive(Clone)]
pub struct EntityAnimationProperties {
    pub state: Arc<str>,
    names: Arc<[String]>,
    values: Vec<AnimationInputValue>,
    overridden: Option<AnimationInputWatch>,
}

#[derive(Clone, Default)]
pub struct AnimationInputWatch(Arc<AtomicBool>);

impl AnimationInputWatch {
    pub fn has_overrides(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl EntityAnimationProperties {
    pub fn new(state: Arc<str>, inputs: &BTreeMap<String, AnimationInputValue>) -> Self {
        Self {
            state,
            names: inputs.keys().cloned().collect(),
            values: inputs.values().copied().collect(),
            overridden: None,
        }
    }

    pub fn input(&self, name: &str) -> Option<AnimationInputValue> {
        self.input_at(self.input_index(name)?)
    }

    pub fn input_at(&self, index: usize) -> Option<AnimationInputValue> {
        self.values.get(index).copied()
    }

    pub fn inputs(&self) -> impl Iterator<Item = (&str, AnimationInputValue)> + '_ {
        self.names
            .iter()
            .map(String::as_str)
            .zip(self.values.iter().copied())
    }

    pub fn set_input_at(&mut self, index: usize, value: AnimationInputValue) {
        self.values[index] = value;
        if let Some(watch) = &self.overridden {
            watch.0.store(true, Ordering::Relaxed);
        }
    }

    pub fn watch_inputs(&mut self) -> AnimationInputWatch {
        self.overridden
            .get_or_insert_with(AnimationInputWatch::default)
            .clone()
    }

    pub fn input_index(&self, name: &str) -> Option<usize> {
        self.names
            .binary_search_by(|candidate| candidate.as_str().cmp(name))
            .ok()
    }

    pub(super) fn refresh(&mut self, source: &Self) {
        self.state.clone_from(&source.state);
        self.names.clone_from(&source.names);
        self.values.clone_from(&source.values);
    }

    pub(super) fn input_count(&self) -> usize {
        self.values.len()
    }
}
