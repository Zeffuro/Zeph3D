use std::collections::VecDeque;

use zeph_asset::AssetId;

use crate::{ButtonSounds, Ui, WidgetId};

pub const MAX_BUTTON_SOUND_EVENTS: usize = 32;

#[derive(Default)]
pub(super) struct Events(VecDeque<AssetId>);

impl Events {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

impl Ui {
    pub fn drain_button_sounds(&mut self) -> impl Iterator<Item = AssetId> + '_ {
        self.button_audio.0.drain(..)
    }

    pub(super) fn emit_button_sound(
        &mut self,
        id: WidgetId,
        binding: impl FnOnce(&ButtonSounds) -> &Option<AssetId>,
    ) {
        let Some(asset) = self
            .navigation_item(id)
            .filter(|item| item.enabled)
            .and_then(|item| {
                self.document.nodes[item.node_index]
                    .button_appearance
                    .as_deref()
            })
            .and_then(|name| self.document.button_appearances.get(name))
            .and_then(|appearance| binding(&appearance.sounds).as_ref())
        else {
            return;
        };
        let asset = asset.clone();
        if self.button_audio.0.len() == MAX_BUTTON_SOUND_EVENTS {
            self.button_audio.0.pop_front();
        }
        self.button_audio.0.push_back(asset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Direction, Document, Intent, Layer,
        menu::{Command, Menu, PointerPhase},
    };

    fn document() -> anyhow::Result<Document> {
        Document::from_json(br#"{
          "schema_version": 2,
          "startup_layer": "pause",
          "button_appearances": {
            "menu": {"sounds": {"hover":"audio/hover", "focus":"audio/focus", "activate":"audio/press"}}
          },
          "nodes": [
            {"id":1,"layer":"pause","kind":{"type":"button","intent":"resume"},
             "layout":{"size":[100,40]},"button_appearance":"menu"},
            {"id":2,"layer":"pause","kind":{"type":"button","intent":"open_settings"},
             "layout":{"size":[100,40],"offset":[120,0]},"button_appearance":"menu"},
            {"id":3,"layer":"pause","kind":{"type":"button","intent":"resume"},
             "layout":{"size":[100,40],"offset":[240,0]},"button_appearance":"menu","disabled":true},
            {"id":4,"layer":"settings","kind":{"type":"button","intent":"cancel_settings"},
             "layout":{"size":[100,40],"offset":[120,0]},"button_appearance":"menu"}
          ]
        }"#)
    }

    #[test]
    fn button_sounds_follow_navigation_pointer_entry_and_successful_release() -> anyhow::Result<()>
    {
        let mut ui = Ui::new(document()?)?;
        ui.set_layer(Layer::Pause);
        ui.layout([400.0, 100.0], 1.0, [0.0; 4])?;
        assert_eq!(ui.focus(), Some(1));
        assert_eq!(ui.drain_button_sounds().count(), 0);
        let [first, second, disabled] =
            [1, 2, 3].map(|id| ui.item(id).expect("visible button").rect.center());

        ui.navigate(Direction::Right);
        ui.navigate(Direction::Right);
        assert_eq!(ui.focus(), Some(2));
        assert_eq!(ui.activate(), Some(Intent::OpenSettings));
        ui.pointer_hover(Some(first));
        ui.pointer_hover(Some(first));
        ui.pointer_down(0, first);
        ui.pointer_up(0, second);
        ui.pointer_hover(Some(disabled));
        ui.pointer_down(0, disabled);
        ui.pointer_up(0, disabled);
        ui.pointer_hover(Some(first));
        ui.pointer_down(0, first);
        ui.pointer_cancel(0);
        ui.pointer_up(0, first);
        ui.pointer_down(0, first);
        assert_eq!(ui.pointer_up(0, first), Some(Intent::Resume));
        assert!(
            ui.drain_button_sounds()
                .map(|id| id.as_str().to_owned())
                .eq([
                    "audio/focus",
                    "audio/press",
                    "audio/hover",
                    "audio/hover",
                    "audio/press"
                ])
        );
        Ok(())
    }

    #[test]
    fn button_sounds_survive_page_change_without_replaying_focus_at_a_stationary_pointer()
    -> anyhow::Result<()> {
        let mut menu = Menu::new(document()?)?;
        menu.layout([400.0, 100.0], [0.0; 4])?;
        let position = menu.ui().item(2).unwrap().rect.center();
        for phase in [PointerPhase::Hover, PointerPhase::Down, PointerPhase::Up] {
            menu.command(Command::Pointer {
                id: 0,
                phase,
                position,
            })?;
        }
        assert_eq!(menu.ui().layer(), Layer::Settings);
        menu.command(Command::Pointer {
            id: 0,
            phase: PointerPhase::Hover,
            position,
        })?;
        assert!(
            menu.drain_button_sounds()
                .map(|id| id.as_str().to_owned())
                .eq(["audio/hover", "audio/press"])
        );
        Ok(())
    }
}
