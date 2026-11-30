use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_input::{
    Action, ActionMap, Binding, Context, Control, GamepadControl, Key, MAX_BINDINGS, Modifiers,
};

use crate::preferences;

const VERSION: u8 = 1;
const FILE_LIMIT: u64 = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    original: Binding,
    control: Control,
    modifiers: Modifiers,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Overrides {
    version: u8,
    overrides: Vec<Override>,
}

impl Default for Overrides {
    fn default() -> Self {
        Self {
            version: VERSION,
            overrides: Vec::new(),
        }
    }
}

impl Overrides {
    pub(super) fn effective(&self, authored: &ActionMap) -> Result<ActionMap> {
        let mut map = authored.clone();
        for entry in &self.overrides {
            let index = authored
                .bindings
                .iter()
                .position(|binding| *binding == entry.original)
                .with_context(|| {
                    format!(
                        "the authored binding for {} changed",
                        entry.original.action.name()
                    )
                })?;
            map.bindings[index].control = entry.control;
            map.bindings[index].modifiers = entry.modifiers;
        }
        map.validate()?;
        for entry in &self.overrides {
            entry.check_conflicts(&map)?;
        }
        Ok(map)
    }

    pub(super) fn replace(
        &mut self,
        authored: &ActionMap,
        index: usize,
        control: Control,
        modifiers: Modifiers,
    ) -> Result<()> {
        let original = *authored
            .bindings
            .get(index)
            .context("unknown input binding")?;
        ensure!(rebindable(original), "this binding cannot be changed");
        let mut candidate = self.clone();
        let existing = candidate
            .overrides
            .iter()
            .position(|entry| entry.original == original);
        if control == original.control && modifiers == original.modifiers {
            if let Some(existing) = existing {
                candidate.overrides.remove(existing);
            }
        } else {
            let entry = Override {
                original,
                control,
                modifiers,
            };
            entry.validate()?;
            if let Some(existing) = existing {
                candidate.overrides[existing] = entry;
            } else {
                ensure!(
                    candidate.overrides.len() < MAX_BINDINGS,
                    "too many input overrides"
                );
                candidate.overrides.push(entry);
            }
        }
        candidate.effective(authored)?;
        *self = candidate;
        Ok(())
    }

    pub(super) fn load(path: &Path) -> Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
        };
        let mut bytes = Vec::new();
        file.take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("read {}", path.display()))?;
        ensure!(
            bytes.len() as u64 <= FILE_LIMIT,
            "{} exceeds 128 KiB",
            path.display()
        );
        let loaded: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("decode {}", path.display()))?;
        ensure!(
            loaded.version == VERSION,
            "unsupported input override version {}",
            loaded.version
        );
        ensure!(
            loaded.overrides.len() <= MAX_BINDINGS,
            "too many input overrides"
        );
        for (index, entry) in loaded.overrides.iter().enumerate() {
            entry.validate()?;
            ensure!(
                !loaded.overrides[..index]
                    .iter()
                    .any(|other| other.original == entry.original),
                "duplicate input override for {}",
                entry.original.action.name(),
            );
        }
        Ok(loaded)
    }

    pub(super) fn save(&self, path: &Path, before: &Self) -> Result<()> {
        preferences::save_snapshot(path, before, self, Self::load)
    }
}

impl Override {
    fn validate(&self) -> Result<()> {
        ensure!(rebindable(self.original), "this binding cannot be changed");
        ensure!(
            self.control != self.original.control || self.modifiers != self.original.modifiers,
            "an input override must change its authored binding"
        );
        match (self.original.control, self.control) {
            (Control::Gamepad(_), Control::Gamepad(control)) => {
                ensure!(
                    self.modifiers == Modifiers::default(),
                    "gamepad controls cannot require modifiers"
                );
                ensure!(
                    !GamepadControl::ALL
                        .into_iter()
                        .any(|source| source.legacy_fallback() == Some(control)),
                    "choose a physical gamepad control"
                );
            }
            (Control::Gamepad(_), _) | (_, Control::Gamepad(_)) => {
                anyhow::bail!("choose a control from the same device group");
            }
            (_, Control::Touch(control)) => {
                ensure!(control.is_recordable(), "choose a physical touch gesture");
                ensure!(
                    self.modifiers == Modifiers::default(),
                    "touch gestures cannot require modifiers"
                );
            }
            (_, Control::Keyboard(_) | Control::Mouse(_)) => {
                ensure!(
                    !matches!(self.control, Control::Keyboard(Key::Escape | Key::Tab))
                        && !(self.control == Control::Keyboard(Key::Space) && self.modifiers.shift),
                    "this chord is reserved by the player"
                );
            }
        }
        Ok(())
    }

    fn check_conflicts(&self, map: &ActionMap) -> Result<()> {
        let fallback = match self.control {
            Control::Gamepad(control) => control.legacy_fallback().map(Control::Gamepad),
            _ => None,
        };
        for binding in &map.bindings {
            if binding.context != self.original.context || binding.action == self.original.action {
                continue;
            }
            let shadows_cancel = binding.action == Action::Cancel
                && binding.control == self.control
                && includes_modifiers(self.modifiers, binding.modifiers);
            ensure!(
                Some(binding.control) != fallback && !shadows_cancel,
                "this input is already used for {}",
                binding.action.name()
            );
        }
        Ok(())
    }
}

fn includes_modifiers(actual: Modifiers, required: Modifiers) -> bool {
    (!required.shift || actual.shift)
        && (!required.control || actual.control)
        && (!required.alt || actual.alt)
        && (!required.logo || actual.logo)
}

pub(super) fn rebindable(binding: Binding) -> bool {
    binding.context == Context::Gameplay
        && binding.action != Action::Cancel
        && !matches!(binding.control, Control::Touch(control) if !control.is_recordable())
}

pub(super) fn path(settings: &Path) -> PathBuf {
    let mut sidecar = settings.as_os_str().to_owned();
    sidecar.push(".controls.json");
    PathBuf::from(sidecar)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use zeph_input::{ActionName, MouseControl, TouchControl};

    use super::*;

    fn index(map: &ActionMap, context: Context, control: Control) -> usize {
        map.bindings
            .iter()
            .position(|binding| binding.context == context && binding.control == control)
            .unwrap()
    }

    #[test]
    fn input_overrides_round_trip_uses_exact_authored_binding() -> Result<()> {
        let mut authored = ActionMap::default();
        let name = ActionName::new("use_scanner")?;
        let edited = authored.bindings.len();
        authored.named_actions.push(name);
        authored.bindings.push(Binding {
            action: Action::Named(name),
            context: Context::Gameplay,
            control: Control::Keyboard(Key::G),
            modifiers: Modifiers::default(),
        });
        let directory = tempfile::tempdir()?;
        let settings = directory.path().join("settings.json");
        let sidecar = path(&settings);
        fs::write(&settings, "{}")?;
        let before = Overrides::load(&sidecar)?;
        let mut overrides = before.clone();
        let control = Control::Mouse(MouseControl::WheelUp);
        let modifiers = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        overrides.replace(&authored, edited, control, modifiers)?;
        overrides.save(&sidecar, &before)?;

        let reloaded = Overrides::load(&sidecar)?;
        assert_eq!(reloaded, overrides);
        assert_eq!(fs::read_to_string(&settings)?, "{}");
        let mut expected = authored.clone();
        expected.bindings[edited].control = control;
        expected.bindings[edited].modifiers = modifiers;
        assert_eq!(reloaded.effective(&authored)?, expected);

        authored.bindings.rotate_right(1);
        assert_eq!(
            reloaded.effective(&authored)?.bindings[0],
            expected.bindings[edited]
        );
        authored.bindings[0].control = Control::Keyboard(Key::H);
        assert!(
            reloaded
                .effective(&authored)
                .unwrap_err()
                .to_string()
                .contains("authored binding")
        );
        Ok(())
    }

    #[test]
    fn input_overrides_reject_conflicting_chords_without_mutating() -> Result<()> {
        let mut authored = ActionMap::default();
        let edited = index(&authored, Context::Gameplay, Control::Keyboard(Key::W));
        let cancel = index(&authored, Context::Gameplay, Control::Keyboard(Key::Escape));
        authored.bindings[cancel].control = Control::Keyboard(Key::P);
        let mut overrides = Overrides::default();
        overrides.replace(
            &authored,
            edited,
            Control::Keyboard(Key::G),
            Modifiers::default(),
        )?;
        let snapshot = overrides.clone();

        let duplicate = overrides
            .replace(
                &authored,
                edited,
                Control::Keyboard(Key::S),
                Modifiers::default(),
            )
            .unwrap_err();
        assert!(duplicate.to_string().contains("duplicate input binding"));
        let shadowed_cancel = overrides
            .replace(
                &authored,
                edited,
                Control::Keyboard(Key::P),
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            )
            .unwrap_err();
        assert!(
            shadowed_cancel
                .to_string()
                .contains("already used for cancel")
        );
        assert_eq!(overrides, snapshot);
        Ok(())
    }

    #[test]
    fn input_overrides_preserve_gamepad_fallback_and_allow_restore() -> Result<()> {
        let authored = ActionMap::default();
        let original = Control::Gamepad(GamepadControl::Left);
        let edited = index(&authored, Context::Gameplay, original);
        let mut overrides = Overrides::default();
        let modifiers = Modifiers::default();

        let conflict = overrides
            .replace(
                &authored,
                edited,
                Control::Gamepad(GamepadControl::Start),
                modifiers,
            )
            .unwrap_err();
        assert!(conflict.to_string().contains("already used for cancel"));
        assert_eq!(overrides, Overrides::default());
        let physical = Control::Gamepad(GamepadControl::DpadLeft);
        overrides.replace(&authored, edited, physical, modifiers)?;
        assert_eq!(
            overrides.effective(&authored)?.bindings[edited].control,
            physical
        );
        overrides.replace(&authored, edited, original, modifiers)?;
        assert_eq!(overrides, Overrides::default());
        assert_eq!(overrides.effective(&authored)?, authored);
        Ok(())
    }

    #[test]
    fn input_overrides_preserve_protected_bindings_and_device_groups() {
        let authored = ActionMap::default();
        let keyboard = Control::Keyboard(Key::G);
        let mut overrides = Overrides::default();
        let modifiers = Modifiers::default();
        for edited in [
            index(&authored, Context::Menu, Control::Keyboard(Key::W)),
            index(&authored, Context::Gameplay, Control::Keyboard(Key::Escape)),
            index(
                &authored,
                Context::Gameplay,
                Control::Touch(TouchControl::Reset),
            ),
            index(
                &authored,
                Context::Gameplay,
                Control::Gamepad(GamepadControl::Up),
            ),
            authored.bindings.len(),
        ] {
            assert!(
                overrides
                    .replace(&authored, edited, keyboard, modifiers)
                    .is_err()
            );
        }
        let edited = index(&authored, Context::Gameplay, Control::Keyboard(Key::W));
        for control in [
            Control::Keyboard(Key::Escape),
            Control::Keyboard(Key::Tab),
            Control::Gamepad(GamepadControl::DpadUp),
            Control::Touch(TouchControl::Reset),
            Control::Touch(TouchControl::Confirm),
            Control::Touch(TouchControl::Cancel),
        ] {
            assert!(
                overrides
                    .replace(&authored, edited, control, modifiers)
                    .is_err()
            );
        }
        assert_eq!(overrides, Overrides::default());
    }

    #[test]
    fn input_overrides_touch_rows_can_change_devices_and_restore() -> Result<()> {
        let authored = ActionMap::default();
        let drag = Control::Touch(TouchControl::Up);
        let tap = Control::Touch(TouchControl::Tap);
        let edited = index(&authored, Context::Gameplay, drag);
        let mut overrides = Overrides::default();
        let default = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..default
        };
        assert!(overrides.replace(&authored, edited, tap, shift).is_err());
        assert_eq!(overrides, Overrides::default());

        for (control, modifiers) in [
            (Control::Keyboard(Key::G), shift),
            (Control::Mouse(MouseControl::Right), default),
            (tap, default),
        ] {
            overrides.replace(&authored, edited, control, modifiers)?;
            let actual = overrides.effective(&authored)?.bindings[edited];
            assert_eq!(actual.control, control);
            assert_eq!(actual.modifiers, modifiers);
            assert_eq!(actual.action, Action::MoveForward);
        }
        overrides.replace(&authored, edited, drag, default)?;
        assert_eq!(overrides, Overrides::default());
        Ok(())
    }

    #[test]
    fn input_overrides_save_rejects_stale_invalid_and_oversized_files() -> Result<()> {
        let authored = ActionMap::default();
        let edited = index(&authored, Context::Gameplay, Control::Keyboard(Key::W));
        let directory = tempfile::tempdir()?;
        let sidecar = directory.path().join("game.controls.json");
        let before = Overrides::load(&sidecar)?;
        let mut after = before.clone();
        after.replace(
            &authored,
            edited,
            Control::Keyboard(Key::G),
            Modifiers::default(),
        )?;
        after.save(&sidecar, &before)?;
        assert!(before.save(&sidecar, &before).is_err());
        assert_eq!(Overrides::load(&sidecar)?, after);

        for payload in [b"{broken".as_slice(), br#"{"version":2,"overrides":[]}"#] {
            fs::write(&sidecar, payload)?;
            assert!(before.save(&sidecar, &after).is_err());
            assert_eq!(fs::read(&sidecar)?, payload);
        }
        let mut invalid = after.clone();
        invalid.overrides.push(invalid.overrides[0].clone());
        fs::write(&sidecar, serde_json::to_vec(&invalid)?)?;
        assert!(
            Overrides::load(&sidecar)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
        invalid
            .overrides
            .resize(MAX_BINDINGS + 1, after.overrides[0].clone());
        fs::write(&sidecar, serde_json::to_vec(&invalid)?)?;
        assert!(
            Overrides::load(&sidecar)
                .unwrap_err()
                .to_string()
                .contains("too many")
        );
        fs::write(&sidecar, vec![b' '; FILE_LIMIT as usize + 1])?;
        assert!(
            Overrides::load(&sidecar)
                .unwrap_err()
                .to_string()
                .contains("exceeds 128 KiB")
        );
        Ok(())
    }
}
