use std::{collections::HashSet, fmt, sync::Arc};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{valid_gameplay_name, valid_gameplay_text};

pub const MAX_GAMEPLAY_ITEMS: usize = 4096;
pub const MAX_GAMEPLAY_ITEMS_JSON_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplayItem {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, Eq)]
pub struct GameplayItems(Arc<[GameplayItem]>);

impl GameplayItems {
    pub fn as_slice(&self) -> &[GameplayItem] {
        &self.0
    }
}

impl PartialEq for GameplayItems {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl TryFrom<Vec<GameplayItem>> for GameplayItems {
    type Error = &'static str;

    fn try_from(items: Vec<GameplayItem>) -> Result<Self, Self::Error> {
        if items.len() > MAX_GAMEPLAY_ITEMS {
            return Err("item list is limited to 4096 entries");
        }
        let mut ids = HashSet::with_capacity(items.len());
        for item in &items {
            if !valid_gameplay_name(item.id.as_bytes()) {
                return Err(
                    "item IDs must start with a lowercase letter and contain only lowercase letters, digits, hyphens or underscores (up to 64 bytes)",
                );
            }
            if !ids.insert(item.id.as_str()) {
                return Err("item IDs must be unique within the list");
            }
            if !valid_gameplay_text(item.label.as_bytes()) {
                return Err("item labels accept up to 64 printable ASCII bytes");
            }
        }
        Ok(Self(items.into()))
    }
}

impl Serialize for GameplayItems {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Items<'a> {
            items: &'a [GameplayItem],
        }
        Items {
            items: self.as_slice(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for GameplayItems {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Items {
            #[serde(deserialize_with = "read_items")]
            items: Vec<GameplayItem>,
        }
        Self::try_from(Items::deserialize(deserializer)?.items).map_err(de::Error::custom)
    }
}

fn read_items<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<GameplayItem>, D::Error> {
    struct Items;

    impl<'de> de::Visitor<'de> for Items {
        type Value = Vec<GameplayItem>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "an ordered list of up to {MAX_GAMEPLAY_ITEMS} items")
        }

        fn visit_seq<S: de::SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
            let mut items =
                Vec::with_capacity(seq.size_hint().unwrap_or(0).min(MAX_GAMEPLAY_ITEMS));
            while let Some(item) = seq.next_element()? {
                if items.len() == MAX_GAMEPLAY_ITEMS {
                    return Err(de::Error::custom("item list is limited to 4096 entries"));
                }
                items.push(item);
            }
            Ok(items)
        }
    }

    deserializer.deserialize_seq(Items)
}
