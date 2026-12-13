use std::borrow::Cow;

use eframe::egui;
use zeph_ui::Node;

use super::inspector::widget_name;

pub(super) fn compact<'a>(
    ui: &egui::Ui,
    siblings: &[&Node],
    node: &'a Node,
    galley: &egui::Galley,
) -> Option<Cow<'a, str>> {
    let visible = galley.rows.first()?.text();
    let prefix = visible.strip_suffix('…')?;
    if prefix.is_empty() {
        return None;
    }
    let layout = |label: &str| {
        egui::WidgetText::from(label).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            galley.job.wrap.max_width,
            egui::TextStyle::Button,
        )
    };
    let label = widget_name(node);
    let peers = siblings
        .iter()
        .filter(|other| {
            node.id != other.id
                && (node.parent.is_some()
                    || other.layer.unwrap_or_default() == node.layer.unwrap_or_default())
        })
        .map(|other| widget_name(other));

    // Only a peer with a shorter common prefix can change the choice of word.
    let mut shared = label.len();
    let mut collision = false;
    for peer in peers.clone() {
        let Some(rest) = peer.strip_prefix(prefix) else {
            continue;
        };
        if rest.is_empty()
            || (collision && peer.as_bytes().starts_with(&label.as_bytes()[..shared]))
        {
            continue;
        }
        if let [last] = rest.as_bytes()
            && last.is_ascii_graphic()
            && let Some(mark) = galley.rows.first()?.glyphs.last()
            && let Some(section) = galley.job.sections.first()
            && ui.fonts_mut(|f| f.glyph_width(&section.format.font_id, char::from(*last)))
                <= mark.advance_width
        {
            continue;
        }
        let other = layout(peer);
        if !other.elided || !other.rows.first().is_some_and(|row| row.text() == visible) {
            continue;
        }
        collision = true;
        shared = label
            .bytes()
            .take(shared)
            .zip(peer.bytes())
            .take_while(|(a, b)| a == b)
            .count();
    }
    if !collision {
        return None;
    }
    let distinct = |part: &str| !part.is_empty() && !peers.clone().any(|peer| peer.ends_with(part));
    if shared < label.len() {
        let common = zeph_ui::entry_prefix(label, shared);
        let word = common.len()
            - common
                .rsplit(char::is_whitespace)
                .next()
                .unwrap_or_default()
                .len();
        let tail = &label[word..];
        if distinct(tail) {
            let short = format!("…{tail}");
            if !layout(&short).elided {
                return Some(short.into());
            }
            if !layout(tail).elided {
                return Some(tail.into());
            }
        }
        let end = &label[common.len()..];
        if end != tail && distinct(end) {
            let short = format!("…{end}");
            if !layout(&short).elided {
                return Some(short.into());
            }
        }
    }
    let number = format!("#{}", node.id);
    if !layout(&number).elided {
        return Some(number.into());
    }
    let index = siblings.iter().position(|other| other.id == node.id)?;
    Some(format!("{}.", index + 1).into())
}
