use zeph_gameplay::{GameplayItem, GameplayItems};

/// Matches a label against a trimmed, case-insensitive substring.
pub fn item_matches_filter(label: &str, query: &str) -> bool {
    contains_lowercase_query(label, &query.trim().to_lowercase())
}

fn contains_lowercase_query(label: &str, query: &str) -> bool {
    if query.is_empty() {
        true
    } else if label.is_ascii() {
        label
            .as_bytes()
            .windows(query.len())
            .any(|candidate| candidate.eq_ignore_ascii_case(query.as_bytes()))
    } else {
        label.to_lowercase().contains(query)
    }
}

#[derive(Default)]
pub(super) struct ItemData {
    source: GameplayItems,
    query: String,
    matching: Option<Vec<GameplayItem>>,
}

impl ItemData {
    pub fn as_slice(&self) -> &[GameplayItem] {
        self.matching.as_deref().unwrap_or(self.source.as_slice())
    }

    pub fn is_filtered(&self) -> bool {
        self.matching.is_some()
    }

    pub fn has_source_id(&self, id: &str) -> bool {
        self.source.as_slice().iter().any(|item| item.id == id)
    }

    pub fn updated(&self, source: &GameplayItems, query: Option<&str>) -> Option<Self> {
        let query = query.unwrap_or_default().trim();
        if self.source == *source && self.query.eq_ignore_ascii_case(query) {
            return None;
        }
        let matching = (!query.is_empty()).then(|| {
            let lowercase = query.to_lowercase();
            source
                .as_slice()
                .iter()
                .filter(|item| contains_lowercase_query(&item.label, &lowercase))
                .cloned()
                .collect()
        });
        Some(Self {
            source: source.clone(),
            query: query.to_owned(),
            matching,
        })
    }
}
