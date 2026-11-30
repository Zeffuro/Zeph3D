use std::num::NonZeroU16;

use crate::{
    Action, ActionName, Binding, Context, Control, DeviceKind, GamepadControl, Key, Modifiers,
    TouchControl,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

pub const MAX_BINDINGS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "UnvalidatedMap")]
pub struct ActionMap {
    pub bindings: Vec<Binding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub named_actions: Vec<ActionName>,
}

impl ActionMap {
    pub fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }

    pub fn is_default(&self) -> bool {
        self.named_actions.is_empty() && self.bindings.iter().copied().eq(default_bindings())
    }

    pub fn gamepad_hint_control(&self, context: Context, action: Action) -> Option<GamepadControl> {
        self.bindings.iter().find_map(|binding| {
            let Control::Gamepad(control) = binding.control else {
                return None;
            };
            if binding.context != context || binding.action != action {
                return None;
            }
            let mut unclaimed = None;
            let mut overridden = false;
            for source in GamepadControl::ALL
                .into_iter()
                .filter(|source| source.legacy_fallback() == Some(control))
            {
                if self.bindings.iter().any(|binding| {
                    binding.context == context
                        && binding.control == Control::Gamepad(source)
                        && binding.action != action
                }) {
                    overridden = true;
                } else {
                    unclaimed.get_or_insert(source);
                }
            }
            if overridden { unclaimed } else { Some(control) }
        })
    }

    pub(crate) fn resolve(&self) -> Result<ResolvedBindings> {
        ensure!(
            self.bindings.len() <= MAX_BINDINGS,
            "at most {MAX_BINDINGS} input bindings are allowed"
        );
        ensure!(
            self.named_actions.len() <= MAX_BINDINGS,
            "at most {MAX_BINDINGS} named actions are allowed"
        );
        let mut named = self.named_actions.clone();
        named.sort_unstable();
        named.dedup();
        ensure!(
            named.len() == self.named_actions.len(),
            "duplicate named action"
        );
        let mut resolved = ResolvedBindings {
            chords: [[[None; Modifiers::COUNT]; Control::COUNT]; 2],
            named,
        };
        let mut chords = [[[None; Modifiers::COUNT]; Control::COUNT]; 2];
        for binding in &self.bindings {
            let offset = Control::offset(binding.control.kind()) + binding.control.index();
            let modifiers = binding.modifiers.index();
            ensure!(
                modifiers == 0 || binding.control.kind().supports_modifiers(),
                "only keyboard and mouse bindings can require modifiers"
            );
            let chord = &mut chords[binding.context as usize][offset][modifiers];
            let slot = resolved.slot(binding.action)?;
            ensure!(
                chord.replace(slot).is_none(),
                "duplicate input binding for {:?} in {:?} with {:?}",
                binding.control,
                binding.context,
                binding.modifiers
            );
        }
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
                    resolved.chords[context][control][actual] = action;
                }
            }
        }
        resolved.inherit_virtual_gamepad_bindings();
        Ok(resolved)
    }
}

impl Default for ActionMap {
    fn default() -> Self {
        Self {
            bindings: default_bindings().collect(),
            named_actions: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnvalidatedMap {
    #[serde(deserialize_with = "bounded_entries")]
    bindings: Vec<Binding>,
    #[serde(default, deserialize_with = "bounded_entries")]
    named_actions: Vec<ActionName>,
}

fn bounded_entries<'de, D, Entry>(deserializer: D) -> Result<Vec<Entry>, D::Error>
where
    D: Deserializer<'de>,
    Entry: Deserialize<'de>,
{
    struct List<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for List<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                formatter,
                "a list of up to {MAX_BINDINGS} input map entries"
            )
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
    deserializer.deserialize_seq(List(std::marker::PhantomData))
}

impl TryFrom<UnvalidatedMap> for ActionMap {
    type Error = anyhow::Error;

    fn try_from(map: UnvalidatedMap) -> Result<Self> {
        let map = Self {
            bindings: map.bindings,
            named_actions: map.named_actions,
        };
        map.validate()?;
        Ok(map)
    }
}

pub(crate) struct ResolvedBindings {
    chords: [[[Option<NonZeroU16>; Modifiers::COUNT]; Control::COUNT]; 2],
    named: Vec<ActionName>,
}

impl ResolvedBindings {
    fn inherit_virtual_gamepad_bindings(&mut self) {
        let offset = Control::offset(DeviceKind::Gamepad);
        for context in &mut self.chords {
            for control in GamepadControl::ALL {
                let index = offset + control as usize;
                if context[index][0].is_none()
                    && let Some(legacy) = control.legacy_fallback()
                {
                    context[index] = context[offset + legacy as usize];
                }
            }
        }
    }

    pub(crate) fn action_count(&self) -> usize {
        Action::ALL.len() + self.named.len()
    }

    fn slot(&self, action: Action) -> Result<NonZeroU16> {
        let index = if let Action::Named(name) = action {
            Action::ALL.len()
                + self
                    .named
                    .binary_search(&name)
                    .map_err(|_| anyhow::anyhow!("undeclared action {name:?}"))?
        } else {
            action.builtin_index().expect("built-in action")
        };
        Ok(NonZeroU16::new(index as u16 + 1).expect("input slot is nonzero"))
    }

    pub(crate) fn action(&self, index: usize) -> Action {
        if let Some(action) = Action::ALL.get(index) {
            *action
        } else {
            Action::Named(self.named[index - Action::ALL.len()])
        }
    }

    pub(crate) fn resolve_control(
        &self,
        context: Context,
        offset: usize,
        modifiers: Modifiers,
    ) -> Option<usize> {
        self.chords[context as usize][offset][modifiers.index()]
            .map(|slot| usize::from(slot.get()) - 1)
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
