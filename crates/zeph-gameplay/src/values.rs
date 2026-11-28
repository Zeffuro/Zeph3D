use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const MAX_GAMEPLAY_TEXT_BYTES: usize = 64;
pub const GAME_VARIABLE_PREFIX: &str = "game/";

pub fn valid_gameplay_name(bytes: &[u8]) -> bool {
    bytes.len() <= 64
        && bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

pub fn valid_gameplay_reference(bytes: &[u8]) -> bool {
    valid_gameplay_name(
        bytes
            .strip_prefix(GAME_VARIABLE_PREFIX.as_bytes())
            .unwrap_or(bytes),
    )
}

pub fn qualified_game_variables(
    values: &BTreeMap<String, GameplayValue>,
) -> impl Iterator<Item = (String, GameplayValue)> + '_ {
    values
        .iter()
        .map(|(name, value)| (format!("{GAME_VARIABLE_PREFIX}{name}"), value.clone()))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum GameplayValue {
    Integer(i32),
    Number(GameplayNumber),
    Toggle(bool),
    Text(String),
    Items(crate::GameplayItems),
}

impl GameplayValue {
    pub fn integer(&self) -> Option<i32> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(value.get()),
            _ => None,
        }
    }

    pub fn type_label(&self) -> &'static str {
        match self {
            Self::Integer(_) => "Integer",
            Self::Number(_) => "Number",
            Self::Toggle(_) => "Toggle",
            Self::Text(_) => "Text",
            Self::Items(_) => "Item list",
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Text(value) => valid_gameplay_text(value.as_bytes()),
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct GameplayNumber(f64);

impl Eq for GameplayNumber {}

impl GameplayNumber {
    pub const ONE: Self = Self(1.0);
    pub const TWO: Self = Self(2.0);

    pub fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for GameplayNumber {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err("gameplay number must be finite")
        }
    }
}

impl From<GameplayNumber> for f64 {
    fn from(value: GameplayNumber) -> Self {
        value.get()
    }
}

pub fn valid_gameplay_text(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_GAMEPLAY_TEXT_BYTES && bytes.iter().all(|byte| (32..=126).contains(byte))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GameplayValueAction {
    Set {
        value: GameplayValue,
    },
    AddInteger {
        amount: i32,
    },
    SubtractInteger {
        amount: i32,
    },
    MultiplyInteger {
        factor: i32,
    },
    DivideInteger {
        divisor: i32,
    },
    Number {
        operation: GameplayNumberOperation,
        operand: GameplayNumber,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameplayNumberOperation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl GameplayValueAction {
    pub fn valid_for(&self, current: &GameplayValue) -> bool {
        match self {
            Self::Set { value } => {
                std::mem::discriminant(value) == std::mem::discriminant(current) && value.is_valid()
            }
            Self::DivideInteger { divisor: 0 } => false,
            Self::Number { operation, operand } => {
                matches!(current, GameplayValue::Number(_))
                    && (*operation != GameplayNumberOperation::Divide || operand.get() != 0.0)
            }
            _ => matches!(current, GameplayValue::Integer(_)),
        }
    }

    pub fn apply(&self, current: &mut GameplayValue) -> bool {
        if !self.valid_for(current) {
            return false;
        }
        match (self, current) {
            (Self::Set { value }, current) => current.clone_from(value),
            (Self::AddInteger { amount }, GameplayValue::Integer(value)) => {
                *value = value.saturating_add(*amount);
            }
            (Self::SubtractInteger { amount }, GameplayValue::Integer(value)) => {
                *value = value.saturating_sub(*amount);
            }
            (Self::MultiplyInteger { factor }, GameplayValue::Integer(value)) => {
                *value = value.saturating_mul(*factor);
            }
            (Self::DivideInteger { divisor }, GameplayValue::Integer(value)) => {
                *value = value.saturating_div(*divisor);
            }
            (Self::Number { operation, operand }, GameplayValue::Number(value)) => {
                let [left, right] = [value.get(), operand.get()];
                let result = match operation {
                    GameplayNumberOperation::Add => left + right,
                    GameplayNumberOperation::Subtract => left - right,
                    GameplayNumberOperation::Multiply => left * right,
                    GameplayNumberOperation::Divide => left / right,
                };
                *value = GameplayNumber(result.clamp(f64::MIN, f64::MAX));
            }
            _ => unreachable!("validated gameplay action"),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GameplayNumber, GameplayNumberOperation as Op, GameplayValue, GameplayValueAction as Action,
    };

    #[test]
    fn integer_actions_saturate_and_reject_invalid_operands() {
        for (start, action, result) in [
            (15, Action::SubtractInteger { amount: 5 }, 10),
            (i32::MIN, Action::SubtractInteger { amount: 1 }, i32::MIN),
            (15, Action::MultiplyInteger { factor: 2 }, 30),
            (i32::MAX, Action::MultiplyInteger { factor: 2 }, i32::MAX),
            (-15, Action::DivideInteger { divisor: 2 }, -7),
            (i32::MIN, Action::DivideInteger { divisor: -1 }, i32::MAX),
        ] {
            let mut value = GameplayValue::Integer(start);
            assert!(action.apply(&mut value));
            assert_eq!(value, GameplayValue::Integer(result));
            assert!(!action.apply(&mut GameplayValue::Toggle(false)));
        }
        let mut value = GameplayValue::Integer(7);
        let divide_by_zero = Action::DivideInteger { divisor: 0 };
        assert!(!divide_by_zero.valid_for(&value));
        assert!(!divide_by_zero.apply(&mut value));
        assert_eq!(value, GameplayValue::Integer(7));
    }

    #[test]
    fn number_actions_keep_results_finite_and_reject_zero_division() {
        let mut current = GameplayValue::Number(GameplayNumber::TWO);
        let mut apply = |operation, operand, expected| {
            let action = Action::Number {
                operation,
                operand: GameplayNumber::try_from(operand).unwrap(),
            };
            assert_eq!(
                action.apply(&mut current),
                operand != 0.0 || operation != Op::Divide
            );
            assert_eq!(current.number(), Some(expected));
        };
        apply(Op::Add, 0.25, 2.25);
        apply(Op::Subtract, 1.0, 1.25);
        apply(Op::Multiply, 2.0, 2.5);
        apply(Op::Divide, 2.0, 1.25);
        apply(Op::Divide, -0.0, 1.25);
        apply(Op::Multiply, f64::MAX, f64::MAX);
        assert!(GameplayNumber::try_from(f64::NAN).is_err());
        assert!(GameplayNumber::try_from(f64::INFINITY).is_err());
    }
}
