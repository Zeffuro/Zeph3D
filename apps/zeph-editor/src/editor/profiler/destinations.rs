use std::ops::Range;

use zeph_asset::AssetId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::editor) struct LogLocation {
    pub scene: String,
    pub entity: String,
}

impl LogLocation {
    pub(super) fn message_references(message: &str) -> Option<(&str, Option<&str>)> {
        let (after, script_namespace) = [
            ("Transform entity \"", None),
            ("Luau Script on \"", Some("script/")),
            ("Rust Script on \"", Some("plugin/")),
        ]
        .into_iter()
        .find_map(|(prefix, namespace)| {
            message
                .split_once(prefix)
                .map(|(_, after)| (after, namespace))
        })?;
        let (entity, tail) = after.split_once('"')?;
        if entity.is_empty() || entity.len() > 64 || !entity.bytes().all(entity_id_byte) {
            return None;
        }
        let script = script_namespace.and_then(|namespace| {
            let (id, _) = tail.strip_prefix(" (")?.split_once(')')?;
            id.starts_with(namespace).then_some(id)
        });
        Some((entity, script))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::editor) enum LogTarget {
    Entity(LogLocation),
    Script(AssetId),
}

impl LogTarget {
    pub(super) fn label(&self) -> &str {
        match self {
            Self::Entity(location) => &location.entity,
            Self::Script(id) => id.as_str(),
        }
    }

    pub(super) fn action(&self) -> String {
        match self {
            Self::Entity(location) => format!("Select {} in {}", location.entity, location.scene),
            Self::Script(id) => format!("Open {id} in Scripts"),
        }
    }

    pub(super) fn context(&self) -> String {
        match self {
            Self::Entity(location) => format!("Entity {} in {}", location.entity, location.scene),
            Self::Script(id) => format!("Script {id}"),
        }
    }

    pub(super) fn matches(&self, query: &str) -> bool {
        self.label().contains(query)
            || matches!(self, Self::Entity(location) if location.scene.to_lowercase().contains(query))
    }
}

#[derive(Eq, PartialEq)]
pub(super) struct LogLink {
    pub target: LogTarget,
    pub inline: Option<Range<usize>>,
}

impl LogLink {
    pub(super) fn for_message(
        message: &str,
        targets: impl IntoIterator<Item = LogTarget>,
    ) -> Vec<Self> {
        let mut links = Vec::<Self>::new();
        for target in targets {
            if links.iter().any(|link| link.target == target) {
                continue;
            }
            let inline = message
                .match_indices(target.label())
                .map(|(start, label)| start..start + label.len())
                .find(|range| {
                    let before = range
                        .start
                        .checked_sub(1)
                        .map(|pos| message.as_bytes()[pos]);
                    let after = message.as_bytes().get(range.end).copied();
                    !target.label().is_empty()
                        && !before.is_some_and(reference_byte)
                        && !after.is_some_and(reference_byte)
                        && links.iter().all(|link| {
                            link.inline.as_ref().is_none_or(|other| {
                                range.end <= other.start || other.end <= range.start
                            })
                        })
                });
            links.push(Self { target, inline });
        }
        links.sort_by_key(|link| link.inline.as_ref().map_or(0, |range| range.end));
        links
    }
}

fn entity_id_byte(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
}

fn reference_byte(byte: u8) -> bool {
    entity_id_byte(byte) || byte.is_ascii_uppercase() || byte == b'/'
}
