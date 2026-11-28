use std::{borrow::Cow, collections::BTreeMap};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use crate::{Document, Node, TextEffects, TextFace, TextFormat, Widget};

pub const MAX_TEXT_STYLES: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextStyle {
    #[serde(skip_serializing_if = "TextFace::is_default")]
    pub font: TextFace,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typeface: Option<AssetId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(skip_serializing_if = "TextFormat::is_default")]
    pub text_format: TextFormat,
    #[serde(skip_serializing_if = "TextEffects::is_empty")]
    pub text_effects: TextEffects,
}

impl TextStyle {
    pub fn validate_caption(&self, node: &Node) -> Result<()> {
        node.validate_caption_with_font(&node.text, self.font, self.typeface.is_some())
    }

    pub fn validate_name(name: &str) -> Result<()> {
        ensure!(
            (1..=48).contains(&name.len())
                && name.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
                }),
            "text style names must have 1–48 lowercase letters, digits, hyphens or underscores"
        );
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        Self::validate_values(
            self.font,
            self.typeface.as_ref(),
            self.font_size,
            self.text_format,
            self.text_effects,
        )
    }

    pub(crate) fn validate_values(
        font: TextFace,
        typeface: Option<&AssetId>,
        size: Option<f32>,
        format: TextFormat,
        effects: TextEffects,
    ) -> Result<()> {
        if let Some(size) = size {
            ensure!(
                Node::FONT_SIZE_RANGE.contains(&size),
                "font size must be between 6 and 256 UI pixels"
            );
        }
        if let Some(id) = typeface {
            ensure!(
                id.as_str().starts_with("font/"),
                "UI typeface must be a cooked font ID"
            );
            ensure!(
                font == TextFace::Default,
                "a project font replaces the built-in font"
            );
        }
        format.validate()?;
        effects.validate()?;
        Ok(())
    }
}

impl Node {
    pub fn text_style_values(&self) -> TextStyle {
        TextStyle {
            font: self.font,
            typeface: self.typeface.clone(),
            font_size: self.font_size,
            text_format: self.text_format,
            text_effects: self.text_effects,
        }
    }

    pub fn set_text_style_values(&mut self, values: TextStyle) {
        self.font = values.font;
        self.typeface = values.typeface;
        self.font_size = values.font_size;
        self.text_format = values.text_format;
        self.text_effects = values.text_effects;
    }

    pub fn link_text_style(&mut self, name: String) {
        self.text_style = Some(name.into_boxed_str());
        self.set_text_style_values(TextStyle::default());
    }

    pub fn unlink_text_style(&mut self, values: TextStyle) {
        self.text_style = None;
        self.set_text_style_values(values);
    }

    pub fn supports_text_style(&self) -> bool {
        matches!(
            self.kind,
            Widget::Label
                | Widget::ShapedLabel { .. }
                | Widget::Button { .. }
                | Widget::Section { .. }
                | Widget::ItemList { .. }
        )
    }
}

impl Document {
    pub fn styled_node<'a>(&self, node: &'a Node) -> Cow<'a, Node> {
        if let Some(style) = node
            .text_style
            .as_deref()
            .and_then(|name| self.text_styles.get(name))
        {
            let mut styled = node.clone();
            styled.unlink_text_style(style.clone());
            Cow::Owned(styled)
        } else {
            Cow::Borrowed(node)
        }
    }

    pub(crate) fn validate_text_styles(&self) -> Result<()> {
        ensure!(
            self.text_styles.len() <= MAX_TEXT_STYLES,
            "UI document has too many text styles"
        );
        for (name, style) in &self.text_styles {
            TextStyle::validate_name(name)?;
            style
                .validate()
                .with_context(|| format!("text style {name:?}"))?;
        }
        Ok(())
    }

    pub(crate) fn validate_text_style_link(&self, node: &Node) -> Result<()> {
        if let Some(name) = node.text_style.as_deref() {
            ensure!(
                node.supports_text_style(),
                "this widget does not support a text style"
            );
            ensure!(
                self.text_styles.contains_key(name),
                "unknown UI text style {name:?}"
            );
            ensure!(
                node.text_style_values() == TextStyle::default(),
                "linked text style cannot also have local typography"
            );
        }
        Ok(())
    }

    pub(crate) fn apply_text_styles(&mut self) {
        let styles = std::mem::take(&mut self.text_styles);
        for node in &mut self.nodes {
            if let Some(style) = node.text_style.as_deref().and_then(|name| styles.get(name)) {
                node.unlink_text_style(style.clone());
            }
        }
    }
}

pub(crate) fn deserialize_styles<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, TextStyle>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Styles;

    impl<'de> serde::de::Visitor<'de> for Styles {
        type Value = BTreeMap<String, TextStyle>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a map of uniquely named text styles")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut styles = BTreeMap::new();
            while let Some((name, style)) = map.next_entry::<String, TextStyle>()? {
                if styles.len() == MAX_TEXT_STYLES || styles.contains_key(&name) {
                    return Err(serde::de::Error::custom(
                        "too many or duplicate UI text styles",
                    ));
                }
                styles.insert(name, style);
            }
            Ok(styles)
        }
    }

    deserializer.deserialize_map(Styles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_replacement_resolves_text_styles_and_rejects_bad_links_atomically() -> Result<()> {
        let authored = Document::from_json(
            br#"{
            "schema_version":3,
            "nodes":[{"id":1,"text":"Example","kind":{"type":"label"},"text_style":"title"}],
            "text_styles":{"title":{"font":"proportional","font_size":41}}
        }"#,
        )?;
        let mut ui = crate::Ui::new(authored.clone())?;
        let mut changed = authored.clone();
        changed.text_styles.get_mut("title").unwrap().font_size = Some(24.0);
        ui.replace_document(changed.clone())?;
        assert_eq!(ui.document().nodes[0].font_size, Some(24.0));
        assert!(ui.document().nodes[0].uses_proportional_text());
        assert_eq!(authored.nodes[0].text_style.as_deref(), Some("title"));

        changed.text_styles.clear();
        assert!(ui.replace_document(changed).is_err());
        assert_eq!(ui.document().nodes[0].font_size, Some(24.0));
        assert!(
            Document::from_json(
                br#"{
            "schema_version":3,"nodes":[],"text_styles":{"title":{},"title":{}}
        }"#
            )
            .is_err()
        );
        Ok(())
    }
}
