use winit::keyboard::Key;
use zeph_ui::{TextEdit, Ui};

#[derive(Clone, Copy)]
pub(in crate::player) enum Shortcut {
    Copy,
    Cut,
    Paste,
}

impl Shortcut {
    pub(in crate::player) fn from_key(key: &Key) -> Option<Self> {
        let Key::Character(key) = key else {
            return None;
        };
        match key.as_str() {
            "c" | "C" => Some(Self::Copy),
            "x" | "X" => Some(Self::Cut),
            "v" | "V" => Some(Self::Paste),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(in crate::player) struct Clipboard(Option<arboard::Clipboard>);

impl Clipboard {
    pub(in crate::player) fn edit(
        &mut self,
        field: &Ui,
        shortcut: Shortcut,
    ) -> Result<Option<TextEdit>, arboard::Error> {
        if !field.editing_text() || field.composing_text() {
            return Ok(None);
        }
        match shortcut {
            Shortcut::Copy | Shortcut::Cut => {
                let Some(text) = field.selected_entry_text() else {
                    return Ok(None);
                };
                self.connection()?.set_text(text)?;
                Ok(matches!(shortcut, Shortcut::Cut).then_some(TextEdit::Delete))
            }
            Shortcut::Paste => match self.connection()?.get_text() {
                Ok(text) => Ok(TextEdit::from_text_input(&text, field.text_ime())),
                Err(arboard::Error::ContentNotAvailable) => Ok(None),
                Err(error) => Err(error),
            },
        }
    }

    fn connection(&mut self) -> Result<&mut arboard::Clipboard, arboard::Error> {
        if self.0.is_none() {
            self.0 = Some(arboard::Clipboard::new()?);
        }
        Ok(self.0.as_mut().expect("clipboard was initialized"))
    }
}
