use std::{borrow::Cow, collections::BTreeMap, fmt::Write};

use zeph_asset::{AssetId, FontMetadata};

const EDITOR_LICENSES: [(&str, &str); 3] = [
    (
        "c43ff4e6dab645de90672b6a6f6b2cdf131286ff93dc32169b6023f91c8b8edc",
        include_str!("../../../../apps/zeph-editor/fonts/AtkinsonHyperlegible-OFL.txt"),
    ),
    (
        "9dd51647d526d83d45d0784c817ade59d27773d41a3cd11059858d462389e2ec",
        include_str!("../../../../apps/zeph-editor/fonts/JetBrainsMono-OFL.txt"),
    ),
    (
        "ec721de2c0c423da68c5ffc6721b6213ec27536941dab766d152606fd99c55a0",
        include_str!("../../../../apps/zeph-editor/fonts/SourceSans3-OFL.txt"),
    ),
];

#[derive(Default)]
pub(super) struct FontNotices(BTreeMap<AssetId, String>);

impl FontNotices {
    pub(super) fn record(&mut self, asset: &AssetId, source: &[u8]) {
        let hash = blake3::hash(source).to_hex();
        let license = EDITOR_LICENSES
            .iter()
            .find_map(|&(known, text)| (known == hash.as_str()).then_some(text));
        let metadata = FontMetadata::from_bytes(source);
        let mut note = String::new();
        if let Some(license) = license {
            for line in license.trim().lines() {
                writeln!(note, "{line}").expect("writing to String is infallible");
            }
        } else if let Some(metadata) = &metadata {
            for (label, value) in [
                ("Copyright", &metadata.copyright),
                ("Font-declared license", &metadata.license),
                ("Font-declared license URL", &metadata.license_url),
            ] {
                if let Some(value) = value {
                    write_declaration(&mut note, label, value);
                }
            }
        }
        if !note.is_empty() {
            if let Some(family) = metadata.and_then(|font| font.family) {
                let mut header = String::new();
                write_declaration(&mut header, "Font family", &family);
                header.push('\n');
                note.insert_str(0, &header);
            }
            self.0.insert(asset.clone(), note);
        }
    }

    pub(super) fn document(self) -> Cow<'static, str> {
        if self.0.is_empty() {
            return Cow::Borrowed(zeph_render::FONT_NOTICES);
        }
        let mut result = zeph_render::FONT_NOTICES.to_owned();
        for (asset, note) in self.0 {
            write!(result, "\n\nProject font {asset}\n\n{note}")
                .expect("writing to String is infallible");
        }
        Cow::Owned(result)
    }
}

fn write_declaration(document: &mut String, label: &str, value: &str) {
    writeln!(document, "{label}").expect("writing to String is infallible");
    let value = value.replace("\r\n", "\n");
    for line in value.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
        writeln!(document, "  {line}").expect("writing to String is infallible");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATKINSON: &[u8] =
        include_bytes!("../../../../apps/zeph-editor/fonts/AtkinsonHyperlegible-Regular.ttf");
    const JETBRAINS: &[u8] =
        include_bytes!("../../../../apps/zeph-editor/fonts/JetBrainsMono-Regular.ttf");
    const SOURCE_SANS: &[u8] =
        include_bytes!("../../../../apps/zeph-editor/fonts/SourceSans3-Regular.ttf");

    #[test]
    fn project_font_notices_include_full_terms_only_for_the_exact_known_sources()
    -> anyhow::Result<()> {
        let atkinson = AssetId::parse("font/a")?;
        let jetbrains = AssetId::parse("font/b")?;
        let source_sans = AssetId::parse("font/c")?;
        let mut notices = FontNotices::default();
        notices.record(&source_sans, SOURCE_SANS);
        notices.record(&jetbrains, JETBRAINS);
        notices.record(&atkinson, ATKINSON);
        let document = notices.document();
        for (_, license) in EDITOR_LICENSES {
            assert!(document.contains(&license.trim().replace("\r\n", "\n")));
        }
        let [a, b, c] = ["font/a", "font/b", "font/c"]
            .map(|id| document.find(&format!("Project font {id}")).unwrap());
        assert!(a < b && b < c);

        let mut changed = JETBRAINS.to_vec();
        changed.push(0);
        let mut notices = FontNotices::default();
        notices.record(&jetbrains, &changed);
        let document = notices.document();
        assert!(document.contains("Font-declared license"));
        assert!(document.contains("Font family\n  JetBrains Mono"));
        assert!(!document.contains(&EDITOR_LICENSES[1].1.trim().replace("\r\n", "\n")));

        let mut declaration = String::new();
        write_declaration(
            &mut declaration,
            "Font-declared license",
            "Terms\r\nProject font font/unused\u{2028}More terms",
        );
        assert_eq!(
            declaration,
            "Font-declared license\n  Terms\n  Project font font/unused\n  More terms\n"
        );
        Ok(())
    }

    #[test]
    fn project_font_notices_preserve_the_base_notice_without_available_metadata()
    -> anyhow::Result<()> {
        let mut notices = FontNotices::default();
        notices.record(&AssetId::parse("font/unknown")?, b"no font metadata");
        assert_eq!(notices.document(), zeph_render::FONT_NOTICES);
        Ok(())
    }
}
