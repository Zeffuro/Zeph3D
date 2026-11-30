use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{Action, ActionName, Context};

mod strengths;
pub(crate) use strengths::ActionStrengths;

pub(crate) const PLAYER_COUNT: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ActionSet {
    builtin: u16,
    named: Vec<ActionName>,
}

impl ActionSet {
    pub(crate) fn from_builtin(builtin: u16) -> Self {
        Self {
            builtin,
            named: Vec::new(),
        }
    }

    fn contains(&self, action: Action) -> bool {
        if let Action::Named(name) = action {
            self.named.binary_search(&name).is_ok()
        } else {
            self.builtin & (1 << action.builtin_index().expect("built-in action")) != 0
        }
    }

    pub(crate) fn insert(&mut self, action: Action) -> bool {
        if let Action::Named(name) = action {
            match self.named.binary_search(&name) {
                Ok(_) => false,
                Err(index) => {
                    self.named.insert(index, name);
                    true
                }
            }
        } else {
            let bit = 1 << action.builtin_index().expect("built-in action");
            let fresh = self.builtin & bit == 0;
            self.builtin |= bit;
            fresh
        }
    }

    fn clear(&mut self) {
        self.builtin = 0;
        self.named.clear();
    }

    fn iter(&self) -> impl Iterator<Item = Action> + '_ {
        Action::ALL
            .into_iter()
            .enumerate()
            .filter_map(|(index, action)| (self.builtin & (1 << index) != 0).then_some(action))
            .chain(self.named.iter().copied().map(Action::Named))
    }
}

impl Serialize for ActionSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for ActionSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Actions;
        impl<'de> de::Visitor<'de> for Actions {
            type Value = ActionSet;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a list of distinct actions")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(
                self,
                mut values: A,
            ) -> Result<ActionSet, A::Error> {
                let mut actions = ActionSet::default();
                while let Some(action) = values.next_element()? {
                    if !actions.insert(action) {
                        return Err(de::Error::custom("duplicate action in input frame"));
                    }
                    if actions.named.len() > crate::binding::MAX_BINDINGS {
                        return Err(de::Error::custom("too many named actions in input frame"));
                    }
                }
                Ok(actions)
            }
        }
        deserializer.deserialize_seq(Actions)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActionState {
    pub held: bool,
    pub pressed: bool,
    pub released: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PlayerActions {
    pub(crate) held: ActionSet,
    pub(crate) pressed: ActionSet,
    pub(crate) released: ActionSet,
    #[serde(skip_serializing_if = "ActionStrengths::is_empty")]
    pub(crate) strengths: ActionStrengths,
}

impl<'de> Deserialize<'de> for PlayerActions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            held: ActionSet,
            pressed: ActionSet,
            released: ActionSet,
            #[serde(default)]
            strengths: ActionStrengths,
        }
        let Fields {
            held,
            pressed,
            released,
            strengths,
        } = Fields::deserialize(deserializer)?;
        if !strengths.all_held(&held) {
            return Err(de::Error::custom(
                "an analog strength requires a held action",
            ));
        }
        Ok(Self {
            held,
            pressed,
            released,
            strengths,
        })
    }
}

impl PlayerActions {
    pub fn held(&self, action: Action) -> bool {
        self.held.contains(action)
    }

    pub fn pressed(&self, action: Action) -> bool {
        self.pressed.contains(action)
    }

    pub fn released(&self, action: Action) -> bool {
        self.released.contains(action)
    }

    pub fn has_named_press(&self) -> bool {
        !self.pressed.named.is_empty()
    }

    pub fn strength(&self, action: Action) -> f32 {
        if self.held(action) {
            f32::from(self.strengths.magnitude(action)) / f32::from(u16::MAX)
        } else {
            0.0
        }
    }

    pub fn active_actions(&self) -> impl Iterator<Item = (Action, ActionState)> + '_ {
        self.held
            .iter()
            .chain(self.pressed.iter().filter(|&action| !self.held(action)))
            .chain(
                self.released
                    .iter()
                    .filter(|&action| !self.held(action) && !self.pressed(action)),
            )
            .map(|action| {
                (
                    action,
                    ActionState {
                        held: self.held(action),
                        pressed: self.pressed(action),
                        released: self.released(action),
                    },
                )
            })
    }

    pub fn movement(&self) -> [f32; 2] {
        [
            self.direction(Action::MoveLeft, Action::MoveRight),
            self.direction(Action::MoveForward, Action::MoveBack),
        ]
    }

    pub fn camera(&self) -> [f32; 3] {
        [
            self.direction(Action::CameraLeft, Action::CameraRight),
            self.direction(Action::CameraUp, Action::CameraDown),
            self.direction(Action::CameraZoomIn, Action::CameraZoomOut),
        ]
    }

    fn direction(&self, negative: Action, positive: Action) -> f32 {
        let intent = |action| {
            if self.held(action) {
                self.strength(action)
            } else {
                f32::from(u8::from(self.pressed(action)))
            }
        };
        intent(positive) - intent(negative)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InputFrame {
    pub context: Context,
    pub players: [PlayerActions; PLAYER_COUNT],
}

impl InputFrame {
    pub fn has_named_actions(&self) -> bool {
        self.players.iter().any(|player| {
            [&player.held, &player.pressed, &player.released]
                .iter()
                .any(|set| !set.named.is_empty())
        })
    }

    pub fn clear_edges(&mut self) {
        for player in &mut self.players {
            player.pressed.clear();
            player.released.clear();
        }
    }

    pub fn without_edges(mut self) -> Self {
        self.clear_edges();
        self
    }
}
