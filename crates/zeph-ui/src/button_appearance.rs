use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use crate::{Document, Node, Widget};

pub const MAX_BUTTON_APPEARANCES: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ButtonAppearance {
    pub fills: ButtonFills,
    #[serde(skip_serializing_if = "ButtonSounds::is_empty")]
    pub sounds: ButtonSounds,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ButtonSounds {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover: Option<AssetId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<AssetId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activate: Option<AssetId>,
}

impl ButtonSounds {
    pub fn asset_ids(&self) -> impl Iterator<Item = &AssetId> {
        [&self.hover, &self.focus, &self.activate]
            .into_iter()
            .flatten()
    }

    fn is_empty(&self) -> bool {
        self.asset_ids().next().is_none()
    }
}

impl ButtonAppearance {
    pub fn validate_name(name: &str) -> Result<()> {
        ensure!(
            (1..=48).contains(&name.len())
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
                }),
            "button appearance names must have 1–48 lowercase letters, digits, hyphens or underscores"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ButtonFills {
    pub normal: [f32; 3],
    pub hover: [f32; 3],
    pub focus: [f32; 3],
    pub pressed: [f32; 3],
    pub disabled: [f32; 3],
    #[serde(skip_serializing_if = "ButtonFrame::is_default")]
    pub frame: ButtonFrame,
}

impl Default for ButtonFills {
    fn default() -> Self {
        Self {
            normal: [0.055, 0.105, 0.145],
            hover: [0.073, 0.19, 0.24],
            focus: [0.055, 0.29, 0.34],
            pressed: [0.025, 0.135, 0.17],
            disabled: [0.026, 0.045, 0.072],
            frame: ButtonFrame::default(),
        }
    }
}

impl ButtonFills {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.normal,
                self.hover,
                self.focus,
                self.pressed,
                self.disabled,
                self.frame.color,
            ]
            .into_iter()
            .flatten()
            .all(|channel| (0.0..=1.0).contains(&channel)),
            "button fill colors must be in the range from 0 to 1"
        );
        ensure!(
            ButtonFrame::WIDTH_RANGE.contains(&self.frame.width),
            "button frame width must be between 0 and 16 UI pixels"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ButtonFrame {
    pub width: f32,
    pub color: [f32; 3],
}

impl Default for ButtonFrame {
    fn default() -> Self {
        Self {
            width: 0.0,
            color: [0.12, 0.25, 0.30],
        }
    }
}

impl ButtonFrame {
    pub const WIDTH_RANGE: std::ops::RangeInclusive<f32> = 0.0..=16.0;

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Document {
    pub fn button_sound_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.button_appearances
            .values()
            .flat_map(|appearance| appearance.sounds.asset_ids())
    }

    pub fn button_fills<'a>(&'a self, node: &'a Node) -> Option<&'a ButtonFills> {
        node.button_fills.as_deref().or_else(|| {
            node.button_appearance
                .as_deref()
                .and_then(|name| self.button_appearances.get(name))
                .map(|appearance| &appearance.fills)
        })
    }

    pub(crate) fn validate_button_appearances(&self) -> Result<()> {
        ensure!(
            self.button_appearances.len() <= MAX_BUTTON_APPEARANCES,
            "UI document has too many button appearances"
        );
        for (name, appearance) in &self.button_appearances {
            ButtonAppearance::validate_name(name)?;
            appearance.fills.validate()?;
            for id in appearance.sounds.asset_ids() {
                id.audio_relative_path()?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_button_appearance(&self, node: &Node) -> Result<()> {
        if node.button_appearance.is_some() || node.button_fills.is_some() {
            ensure!(
                matches!(node.kind, Widget::Button { .. }),
                "button appearance requires a button widget"
            );
        }
        if let Some(name) = node.button_appearance.as_deref() {
            ensure!(
                self.button_appearances.contains_key(name),
                "unknown UI button appearance {name:?}"
            );
            ensure!(
                node.button_fills.is_none(),
                "linked button appearance cannot have local fills"
            );
        }
        if let Some(fills) = node.button_fills.as_deref() {
            fills.validate()?;
        }
        Ok(())
    }
}

pub(crate) fn deserialize_appearances<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, ButtonAppearance>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Appearances;

    impl<'de> serde::de::Visitor<'de> for Appearances {
        type Value = BTreeMap<String, ButtonAppearance>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a map of uniquely named button appearances")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut appearances = BTreeMap::new();
            while let Some((name, appearance)) = map.next_entry::<String, ButtonAppearance>()? {
                if appearances.len() == MAX_BUTTON_APPEARANCES
                    || appearances.insert(name, appearance).is_some()
                {
                    return Err(serde::de::Error::custom(
                        "too many or duplicate UI button appearances",
                    ));
                }
            }
            Ok(appearances)
        }
    }

    deserializer.deserialize_map(Appearances)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Intent, Layer, Ui, WidgetBranch};

    fn document() -> Result<Document> {
        Document::from_json(
            br#"{
                "schema_version":3,
                "button_appearances":{"menu":{"fills":{"pressed":[1,0,0]}}},
                "nodes":[
                    {"id":1,"kind":{"type":"button","intent":"pause"},
                     "button_appearance":"menu","layout":{"size":[30,30]}},
                    {"id":2,"kind":{"type":"button","intent":"pause"},
                     "button_appearance":"menu","layout":{"offset":[40,0],"size":[30,30]}}
                ]
            }"#,
        )
    }

    #[test]
    fn button_appearance_validates_links_and_preserves_a_copied_face() -> Result<()> {
        let authored = document()?;
        let mut bad = authored.clone();
        bad.nodes[0].kind = Widget::Panel;
        assert!(bad.validate().is_err());
        bad.nodes = authored.nodes.clone();
        bad.button_appearances
            .get_mut("menu")
            .unwrap()
            .fills
            .frame
            .width = 17.0;
        assert!(bad.validate().is_err());
        bad.button_appearances.clear();
        assert!(bad.validate().is_err());
        assert!(
            Document::from_json(
                br#"{"schema_version":3,"nodes":[],"button_appearances":{"menu":{},"menu":{}}}"#,
            )
            .is_err()
        );

        let mut other = Document::from_json(br#"{"schema_version":3,"nodes":[]}"#)?;
        let copy = WidgetBranch::capture(&authored, 1)?;
        let id = copy.insert(&mut other, Layer::Hud, None)?;
        let button = other.nodes.iter().find(|node| node.id == id).unwrap();
        assert_eq!(button.button_appearance, None);
        assert_eq!(
            other.button_fills(button),
            authored.button_fills(&authored.nodes[0])
        );
        Ok(())
    }

    #[test]
    fn button_appearance_pointer_hold_rearms_and_keeps_each_contact_separate() -> Result<()> {
        let mut ui = Ui::new(document()?)?;
        ui.layout([100.0; 2], 1.0, [0.0; 4])?;
        let a = [5.0, 5.0];
        let b = [45.0, 5.0];
        assert_eq!(ui.focus(), Some(1));
        let revision = ui.paint_revision();
        assert_eq!(ui.pointer_down(1, a), None);
        assert_ne!(ui.paint_revision(), revision);
        assert!(ui.button_pressed(1));
        ui.pointer_down(2, b);
        assert!(ui.button_pressed(1) && ui.button_pressed(2));
        let revision = ui.paint_revision();
        ui.pointer_move(1, b);
        assert!(!ui.button_pressed(1) && ui.button_pressed(2));
        assert_ne!(ui.paint_revision(), revision);
        ui.pointer_move(1, a);
        assert!(ui.button_pressed(1));
        ui.pointer_cancel(1);
        assert!(!ui.button_pressed(1) && ui.button_pressed(2));
        assert_eq!(ui.pointer_up(1, a), None);
        assert_eq!(ui.pointer_up(2, b), Some(Intent::Pause));
        assert!(!ui.button_pressed(2));
        ui.pointer_down(1, a);
        ui.set_disabled(1, true)?;
        assert!(!ui.button_pressed(1));
        assert_eq!(ui.pointer_up(1, a), None);
        Ok(())
    }
}
