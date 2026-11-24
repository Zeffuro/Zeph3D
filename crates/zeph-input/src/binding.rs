use crate::{
    Action, Binding, Context, Control, DeviceKind, GamepadControl, Key, Modifiers, TouchControl,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

pub const MAX_BINDINGS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "UnvalidatedMap")]
pub struct ActionMap {
    pub bindings: Vec<Binding>,
}

impl ActionMap {
    pub fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }

    pub fn is_default(&self) -> bool {
        self.bindings.iter().copied().eq(default_bindings())
    }

    pub(crate) fn resolve(&self) -> Result<ResolvedBindings> {
        ensure!(
            self.bindings.len() <= MAX_BINDINGS,
            "at most {MAX_BINDINGS} input bindings are allowed"
        );
        let mut chords = [[[None; Modifiers::COUNT]; Control::COUNT]; 2];
        for binding in &self.bindings {
            let offset = Control::offset(binding.control.kind()) + binding.control.index();
            let modifiers = binding.modifiers.index();
            ensure!(
                modifiers == 0 || binding.control.kind() == DeviceKind::Keyboard,
                "only keyboard bindings can require modifiers"
            );
            let chord = &mut chords[binding.context as usize][offset][modifiers];
            ensure!(
                chord.replace(binding.action).is_none(),
                "duplicate input binding for {:?} in {:?} with {:?}",
                binding.control,
                binding.context,
                binding.modifiers
            );
        }
        let mut resolved = ResolvedBindings::default();
        for (context, controls) in chords.iter().enumerate() {
            for (control, chords) in controls.iter().enumerate() {
                for actual in 0..Modifiers::COUNT {
                    let mut action = None;
                    let mut specificity = 0;
                    let mut ambiguous = false;
                    for (required, candidate) in chords.iter().copied().enumerate() {
                        let Some(candidate) = candidate else { continue };
                        if actual & required != required {
                            continue;
                        }
                        let priority = required.count_ones();
                        if action.is_none() || priority > specificity {
                            action = Some(candidate);
                            specificity = priority;
                            ambiguous = false;
                        } else if priority == specificity && action != Some(candidate) {
                            ambiguous = true;
                        }
                    }
                    if ambiguous {
                        let binding = self
                            .bindings
                            .iter()
                            .find(|binding| {
                                binding.context as usize == context
                                    && Control::offset(binding.control.kind())
                                        + binding.control.index()
                                        == control
                            })
                            .unwrap();
                        anyhow::bail!(
                            "ambiguous input chords for {:?} in {:?}",
                            binding.control,
                            binding.context
                        );
                    }
                    resolved.0[context][control][actual] = action;
                }
            }
        }
        Ok(resolved)
    }
}

impl Default for ActionMap {
    fn default() -> Self {
        Self {
            bindings: default_bindings().collect(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnvalidatedMap {
    #[serde(deserialize_with = "bounded_bindings")]
    bindings: Vec<Binding>,
}

fn bounded_bindings<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Binding>, D::Error> {
    struct List;
    impl<'de> serde::de::Visitor<'de> for List {
        type Value = Vec<Binding>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(formatter, "a list of up to {MAX_BINDINGS} bindings")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut bindings = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(MAX_BINDINGS));
            while let Some(binding) = seq.next_element()? {
                if bindings.len() == MAX_BINDINGS {
                    return Err(serde::de::Error::invalid_length(MAX_BINDINGS + 1, &self));
                }
                bindings.push(binding);
            }
            Ok(bindings)
        }
    }
    deserializer.deserialize_seq(List)
}

impl TryFrom<UnvalidatedMap> for ActionMap {
    type Error = anyhow::Error;

    fn try_from(map: UnvalidatedMap) -> Result<Self> {
        let map = Self {
            bindings: map.bindings,
        };
        map.validate()?;
        Ok(map)
    }
}

pub(crate) struct ResolvedBindings([[[Option<Action>; Modifiers::COUNT]; Control::COUNT]; 2]);

impl Default for ResolvedBindings {
    fn default() -> Self {
        Self([[[None; Modifiers::COUNT]; Control::COUNT]; 2])
    }
}

impl ResolvedBindings {
    pub(crate) fn action(
        &self,
        context: Context,
        offset: usize,
        modifiers: Modifiers,
    ) -> Option<Action> {
        self.0[context as usize][offset][modifiers.index()]
    }
}

fn default_bindings() -> impl Iterator<Item = Binding> {
    use Action::*;
    use Control::{Gamepad, Keyboard, Touch};

    const CONTROLS: [(Control, Action); 25] = [
        (Keyboard(Key::A), MoveLeft),
        (Keyboard(Key::ArrowLeft), MoveLeft),
        (Keyboard(Key::D), MoveRight),
        (Keyboard(Key::ArrowRight), MoveRight),
        (Keyboard(Key::W), MoveForward),
        (Keyboard(Key::ArrowUp), MoveForward),
        (Keyboard(Key::S), MoveBack),
        (Keyboard(Key::ArrowDown), MoveBack),
        (Keyboard(Key::R), Reset),
        (Keyboard(Key::Enter), Confirm),
        (Keyboard(Key::Escape), Cancel),
        (Gamepad(GamepadControl::Left), MoveLeft),
        (Gamepad(GamepadControl::Right), MoveRight),
        (Gamepad(GamepadControl::Up), MoveForward),
        (Gamepad(GamepadControl::Down), MoveBack),
        (Gamepad(GamepadControl::Reset), Reset),
        (Gamepad(GamepadControl::Confirm), Confirm),
        (Gamepad(GamepadControl::Cancel), Cancel),
        (Touch(TouchControl::Left), MoveLeft),
        (Touch(TouchControl::Right), MoveRight),
        (Touch(TouchControl::Up), MoveForward),
        (Touch(TouchControl::Down), MoveBack),
        (Touch(TouchControl::Reset), Reset),
        (Touch(TouchControl::Confirm), Confirm),
        (Touch(TouchControl::Cancel), Cancel),
    ];
    [Context::Gameplay, Context::Menu]
        .into_iter()
        .flat_map(|context| {
            CONTROLS.into_iter().map(move |(control, action)| Binding {
                action,
                context,
                control,
                modifiers: Modifiers::default(),
            })
        })
        .chain(std::iter::once(Binding {
            action: Confirm,
            context: Context::Menu,
            control: Keyboard(Key::Space),
            modifiers: Modifiers::default(),
        }))
        .chain(
            [
                (Keyboard(Key::Space), Jump),
                (Keyboard(Key::E), Interact),
                (Keyboard(Key::F), Ability),
                (Gamepad(GamepadControl::Jump), Jump),
                (Gamepad(GamepadControl::Interact), Interact),
                (Gamepad(GamepadControl::Ability), Ability),
                (Keyboard(Key::J), CameraLeft),
                (Keyboard(Key::L), CameraRight),
                (Keyboard(Key::I), CameraUp),
                (Keyboard(Key::K), CameraDown),
                (Keyboard(Key::U), CameraZoomIn),
                (Keyboard(Key::O), CameraZoomOut),
                (Gamepad(GamepadControl::LookLeft), CameraLeft),
                (Gamepad(GamepadControl::LookRight), CameraRight),
                (Gamepad(GamepadControl::LookUp), CameraUp),
                (Gamepad(GamepadControl::LookDown), CameraDown),
                (Gamepad(GamepadControl::LeftTrigger), CameraZoomIn),
                (Gamepad(GamepadControl::RightTrigger), CameraZoomOut),
            ]
            .into_iter()
            .map(|(control, action)| Binding {
                action,
                context: Context::Gameplay,
                control,
                modifiers: Modifiers::default(),
            }),
        )
}
