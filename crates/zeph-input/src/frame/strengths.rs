use serde::{Deserialize, Deserializer, Serialize, de};

use super::ActionSet;
use crate::Action;
use crate::binding::MAX_BINDINGS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Strength {
    action: Action,
    magnitude: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct ActionStrengths(Vec<Strength>);

impl ActionStrengths {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn find(&self, action: Action) -> Result<usize, usize> {
        self.0
            .binary_search_by(|row| row.action.name().cmp(action.name()))
    }

    pub(crate) fn insert(&mut self, action: Action, magnitude: u16) -> bool {
        match self.find(action) {
            Ok(_) => false,
            Err(index) => {
                self.0.insert(index, Strength { action, magnitude });
                true
            }
        }
    }

    pub(super) fn magnitude(&self, action: Action) -> u16 {
        self.find(action)
            .map_or(u16::MAX, |index| self.0[index].magnitude)
    }

    pub(super) fn all_held(&self, held: &ActionSet) -> bool {
        self.0.iter().all(|row| held.contains(row.action))
    }
}

impl<'de> Deserialize<'de> for ActionStrengths {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Strengths;
        impl<'de> de::Visitor<'de> for Strengths {
            type Value = ActionStrengths;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("distinct fractional strengths for held actions")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut rows: A,
            ) -> Result<Self::Value, A::Error> {
                let mut strengths = ActionStrengths::default();
                while let Some(Strength { action, magnitude }) = rows.next_element()? {
                    if strengths.0.len() == MAX_BINDINGS
                        || matches!(magnitude, 0 | u16::MAX)
                        || !strengths.insert(action, magnitude)
                    {
                        return Err(de::Error::custom("invalid analog action strength"));
                    }
                }
                Ok(strengths)
            }
        }
        deserializer.deserialize_seq(Strengths)
    }
}
