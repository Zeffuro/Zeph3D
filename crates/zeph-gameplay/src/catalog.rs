use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fmt,
    marker::PhantomData,
    sync::Arc,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::valid_gameplay_name;

pub const MAX_CATALOG_RECORDS: usize = 4096;
pub const MAX_DIALOGUE_CHOICES: usize = 8;
pub const MAX_QUEST_STAGES: usize = 16;
const SHORT_TEXT_BYTES: usize = 128;
const LONG_TEXT_BYTES: usize = 512;

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogItem {
    #[serde(deserialize_with = "read_short")]
    pub name: String,
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "read_long"
    )]
    pub description: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogQuest {
    #[serde(deserialize_with = "read_short")]
    pub title: String,
    #[serde(deserialize_with = "read_long")]
    pub objective: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_link"
    )]
    pub required_item: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_link"
    )]
    pub dialogue: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_stages"
    )]
    pub stages: Vec<CatalogQuestStage>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogQuestStage {
    #[serde(deserialize_with = "read_id")]
    pub id: String,
    #[serde(deserialize_with = "read_long")]
    pub objective: String,
    #[serde(deserialize_with = "read_id")]
    pub signal: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_link"
    )]
    pub required_item: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogDialogue {
    #[serde(deserialize_with = "read_short")]
    pub speaker: String,
    #[serde(deserialize_with = "read_long")]
    pub text: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_link"
    )]
    pub next: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "read_choices"
    )]
    pub choices: Vec<CatalogDialogueChoice>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogDialogueChoice {
    #[serde(deserialize_with = "read_id")]
    pub id: String,
    #[serde(deserialize_with = "read_short")]
    pub label: String,
    #[serde(deserialize_with = "read_id")]
    pub next: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct CatalogDraft {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, CatalogItem>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub quests: BTreeMap<String, CatalogQuest>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub dialogues: BTreeMap<String, CatalogDialogue>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GameplayCatalog(Arc<CatalogDraft>);

impl GameplayCatalog {
    pub fn items(&self) -> &BTreeMap<String, CatalogItem> {
        &self.0.items
    }

    pub fn quests(&self) -> &BTreeMap<String, CatalogQuest> {
        &self.0.quests
    }

    pub fn dialogues(&self) -> &BTreeMap<String, CatalogDialogue> {
        &self.0.dialogues
    }

    pub fn draft(&self) -> CatalogDraft {
        self.0.as_ref().clone()
    }

    pub fn is_empty(&self) -> bool {
        self.items().is_empty() && self.quests().is_empty() && self.dialogues().is_empty()
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct CatalogError(String);

impl fmt::Display for CatalogError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for CatalogError {}

impl TryFrom<CatalogDraft> for GameplayCatalog {
    type Error = CatalogError;

    fn try_from(draft: CatalogDraft) -> Result<Self, Self::Error> {
        let count = draft.items.len() + draft.quests.len() + draft.dialogues.len();
        if count > MAX_CATALOG_RECORDS {
            return Err(CatalogError(record_limit()));
        }
        for (id, item) in &draft.items {
            validate_record(
                "item",
                id,
                [
                    ("name", &item.name, SHORT_TEXT_BYTES, false),
                    ("description", &item.description, LONG_TEXT_BYTES, true),
                ],
            )?;
        }
        for (id, quest) in &draft.quests {
            validate_record(
                "quest",
                id,
                [
                    ("title", &quest.title, SHORT_TEXT_BYTES, false),
                    ("objective", &quest.objective, LONG_TEXT_BYTES, true),
                ],
            )?;
            validate_link(
                "quest",
                id,
                "required_item",
                quest.required_item.as_deref(),
                &draft.items,
            )?;
            validate_link(
                "quest",
                id,
                "dialogue",
                quest.dialogue.as_deref(),
                &draft.dialogues,
            )?;
            validate_stages(id, &quest.stages, &draft.items)?;
        }
        for (id, dialogue) in &draft.dialogues {
            validate_record(
                "dialogue",
                id,
                [
                    ("speaker", &dialogue.speaker, SHORT_TEXT_BYTES, false),
                    ("text", &dialogue.text, LONG_TEXT_BYTES, true),
                ],
            )?;
            validate_link(
                "dialogue",
                id,
                "next",
                dialogue.next.as_deref(),
                &draft.dialogues,
            )?;
            validate_choices(id, &dialogue.choices, &draft.dialogues)?;
        }
        Ok(Self(Arc::new(draft)))
    }
}

fn validate_stages(
    quest: &str,
    stages: &[CatalogQuestStage],
    items: &BTreeMap<String, CatalogItem>,
) -> Result<(), CatalogError> {
    if stages.len() > MAX_QUEST_STAGES {
        return Err(CatalogError(format!(
            "quest {quest:?} is limited to {MAX_QUEST_STAGES} stages"
        )));
    }
    let mut ids = BTreeSet::new();
    for stage in stages {
        let name = format!("quest {quest:?} stage {:?}", stage.id);
        validate_id(&stage.id).map_err(|reason| CatalogError(format!("{name}: {reason}")))?;
        if !ids.insert(stage.id.as_str()) {
            return Err(CatalogError(format!("{name} has a duplicate ID")));
        }
        if stage.objective.trim().is_empty() {
            return Err(CatalogError(format!("{name} needs an objective")));
        }
        validate_text(&stage.objective, LONG_TEXT_BYTES, true)
            .map_err(|reason| CatalogError(format!("{name} objective: {reason}")))?;
        validate_id(&stage.signal)
            .map_err(|reason| CatalogError(format!("{name} signal: {reason}")))?;
        validate_link(
            "quest",
            quest,
            &format!("stage {:?} required_item", stage.id),
            stage.required_item.as_deref(),
            items,
        )?;
    }
    Ok(())
}

fn validate_choices(
    dialogue: &str,
    choices: &[CatalogDialogueChoice],
    dialogues: &BTreeMap<String, CatalogDialogue>,
) -> Result<(), CatalogError> {
    if choices.len() > MAX_DIALOGUE_CHOICES {
        return Err(CatalogError(format!(
            "dialogue {dialogue:?} is limited to {MAX_DIALOGUE_CHOICES} choices"
        )));
    }
    let mut ids = BTreeSet::new();
    for choice in choices {
        let name = format!("dialogue {dialogue:?} choice {:?}", choice.id);
        validate_id(&choice.id).map_err(|reason| CatalogError(format!("{name}: {reason}")))?;
        if !ids.insert(choice.id.as_str()) {
            return Err(CatalogError(format!("{name} has a duplicate ID")));
        }
        if choice.label.trim().is_empty() {
            return Err(CatalogError(format!("{name} needs a label")));
        }
        validate_text(&choice.label, SHORT_TEXT_BYTES, false)
            .map_err(|reason| CatalogError(format!("{name} label: {reason}")))?;
        validate_link(
            "dialogue",
            dialogue,
            &format!("choice {:?} next", choice.id),
            Some(&choice.next),
            dialogues,
        )?;
    }
    Ok(())
}

fn validate_record<const N: usize>(
    kind: &str,
    id: &str,
    fields: [(&str, &str, usize, bool); N],
) -> Result<(), CatalogError> {
    validate_id(id).map_err(|reason| CatalogError(format!("{kind} {id:?}: {reason}")))?;
    for (field, value, limit, multiline) in fields {
        validate_text(value, limit, multiline)
            .map_err(|reason| CatalogError(format!("{kind} {id:?} {field}: {reason}")))?;
    }
    Ok(())
}

fn validate_link<T>(
    kind: &str,
    id: &str,
    field: &str,
    target: Option<&str>,
    records: &BTreeMap<String, T>,
) -> Result<(), CatalogError> {
    if let Some(target) = target {
        validate_id(target).map_err(|reason| {
            CatalogError(format!("{kind} {id:?} {field} {target:?}: {reason}"))
        })?;
        if !records.contains_key(target) {
            return Err(CatalogError(format!(
                "{kind} {id:?} {field} references missing record {target:?}"
            )));
        }
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<(), &'static str> {
    if valid_gameplay_name(id.as_bytes()) {
        Ok(())
    } else {
        Err(
            "IDs must start with a lowercase letter and use at most 64 lowercase letters, digits, hyphens or underscores",
        )
    }
}

fn validate_text(text: &str, limit: usize, multiline: bool) -> Result<(), String> {
    if text.len() > limit {
        return Err(format!("text exceeds {limit} UTF-8 bytes"));
    }
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let invalid = match ch {
            '\r' => !multiline || chars.peek() != Some(&'\n'),
            '\n' | '\u{2028}' | '\u{2029}' => !multiline,
            _ => ch.is_control(),
        };
        if invalid {
            return Err(format!(
                "text contains a disallowed character U+{:04X}",
                u32::from(ch)
            ));
        }
    }
    Ok(())
}

fn record_limit() -> String {
    format!("gameplay catalog is limited to {MAX_CATALOG_RECORDS} total records")
}

impl Serialize for GameplayCatalog {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for GameplayCatalog {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(CatalogDraft::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl<'de> Deserialize<'de> for CatalogDraft {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Kind {
            Items,
            Quests,
            Dialogues,
        }

        struct Draft;
        impl<'de> de::Visitor<'de> for Draft {
            type Value = CatalogDraft;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an object of item, quest and dialogue maps")
            }

            fn visit_map<M: de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<CatalogDraft, M::Error> {
                let (mut items, mut quests, mut dialogues) = (None, None, None);
                let mut remaining = MAX_CATALOG_RECORDS;
                while let Some(kind) = map.next_key()? {
                    match kind {
                        Kind::Items => {
                            read_map(&mut map, &mut items, &mut remaining, "items", "item")?
                        }
                        Kind::Quests => {
                            read_map(&mut map, &mut quests, &mut remaining, "quests", "quest")?
                        }
                        Kind::Dialogues => read_map(
                            &mut map,
                            &mut dialogues,
                            &mut remaining,
                            "dialogues",
                            "dialogue",
                        )?,
                    }
                }
                Ok(CatalogDraft {
                    items: items.unwrap_or_default(),
                    quests: quests.unwrap_or_default(),
                    dialogues: dialogues.unwrap_or_default(),
                })
            }
        }
        deserializer.deserialize_map(Draft)
    }
}

fn read_map<'de, M: de::MapAccess<'de>, T: Deserialize<'de>>(
    map: &mut M,
    output: &mut Option<BTreeMap<String, T>>,
    remaining: &mut usize,
    field: &'static str,
    kind: &'static str,
) -> Result<(), M::Error> {
    use de::Error as _;

    if output.is_some() {
        return Err(M::Error::duplicate_field(field));
    }
    let budget = CatalogMap {
        remaining,
        kind,
        record: PhantomData,
    };
    *output = Some(map.next_value_seed(budget)?);
    Ok(())
}

struct CatalogMap<'a, T> {
    remaining: &'a mut usize,
    kind: &'static str,
    record: PhantomData<T>,
}

impl<'de, T: Deserialize<'de>> de::DeserializeSeed<'de> for CatalogMap<'_, T> {
    type Value = BTreeMap<String, T>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de, T: Deserialize<'de>> de::Visitor<'de> for CatalogMap<'_, T> {
    type Value = BTreeMap<String, T>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "a map keyed by {} ID", self.kind)
    }

    fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        use de::Error as _;

        let mut records = BTreeMap::new();
        while let Some(RecordId(id)) = map.next_key()? {
            let entry = match records.entry(id) {
                Entry::Vacant(entry) => entry,
                Entry::Occupied(entry) => {
                    return Err(M::Error::custom(format!(
                        "duplicate {} ID {:?}",
                        self.kind,
                        entry.key()
                    )));
                }
            };
            if *self.remaining == 0 {
                return Err(M::Error::custom(format!(
                    "{} {:?}: {}",
                    self.kind,
                    entry.key(),
                    record_limit()
                )));
            }
            let record = map.next_value().map_err(|error| {
                M::Error::custom(format!("{} {:?}: {error}", self.kind, entry.key()))
            })?;
            entry.insert(record);
            *self.remaining -= 1;
        }
        Ok(records)
    }
}

struct RecordId(String);

impl<'de> Deserialize<'de> for RecordId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Id;
        impl<'de> de::Visitor<'de> for Id {
            type Value = RecordId;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a stable record ID")
            }

            fn visit_str<E: de::Error>(self, id: &str) -> Result<RecordId, E> {
                validate_id(id).map_err(|reason| {
                    let prefix: String = id.chars().take(64).collect();
                    E::custom(format!("invalid ID {prefix:?}: {reason}"))
                })?;
                Ok(RecordId(id.to_owned()))
            }
        }
        deserializer.deserialize_str(Id)
    }
}

fn read_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(RecordId::deserialize(deserializer)?.0)
}

fn read_choices<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<CatalogDialogueChoice>, D::Error> {
    read_catalog_list(deserializer, MAX_DIALOGUE_CHOICES, "dialogue choices")
}

fn read_stages<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<CatalogQuestStage>, D::Error> {
    read_catalog_list(deserializer, MAX_QUEST_STAGES, "quest stages")
}

fn read_catalog_list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
    limit: usize,
    kind: &'static str,
) -> Result<Vec<T>, D::Error> {
    struct Bounded<T> {
        limit: usize,
        kind: &'static str,
        entry: PhantomData<T>,
    }

    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Bounded<T> {
        type Value = Vec<T>;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(out, "a list of up to {} {}", self.limit, self.kind)
        }

        fn visit_seq<S: de::SeqAccess<'de>>(self, mut seq: S) -> Result<Self::Value, S::Error> {
            let mut entries = Vec::new();
            while entries.len() < self.limit {
                let Some(entry) = seq.next_element()? else {
                    return Ok(entries);
                };
                entries.push(entry);
            }
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_length(self.limit + 1, &self));
            }
            Ok(entries)
        }
    }
    deserializer.deserialize_seq(Bounded {
        limit,
        kind,
        entry: PhantomData,
    })
}

fn read_link<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<RecordId>::deserialize(deserializer)?.map(|id| id.0))
}

fn read_short<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    read_text(deserializer, SHORT_TEXT_BYTES, false)
}

fn read_long<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    read_text(deserializer, LONG_TEXT_BYTES, true)
}

fn read_text<'de, D: Deserializer<'de>>(
    deserializer: D,
    limit: usize,
    multiline: bool,
) -> Result<String, D::Error> {
    struct Text {
        limit: usize,
        multiline: bool,
    }
    impl<'de> de::Visitor<'de> for Text {
        type Value = String;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(out, "text of up to {} UTF-8 bytes", self.limit)
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<String, E> {
            validate_text(text, self.limit, self.multiline).map_err(E::custom)?;
            Ok(text.to_owned())
        }
    }
    deserializer.deserialize_str(Text { limit, multiline })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gameplay_catalog_checks_typed_links_and_allows_dialogue_cycles() -> Result<(), CatalogError>
    {
        let mut draft = CatalogDraft {
            items: [("relay".into(), CatalogItem::default())].into(),
            quests: [(
                "relay".into(),
                CatalogQuest {
                    required_item: Some("relay".into()),
                    dialogue: Some("briefing".into()),
                    ..CatalogQuest::default()
                },
            )]
            .into(),
            dialogues: [(
                "briefing".into(),
                CatalogDialogue {
                    next: Some("briefing".into()),
                    ..CatalogDialogue::default()
                },
            )]
            .into(),
        };
        let catalog = GameplayCatalog::try_from(draft.clone())?;
        let cloned = catalog.clone();
        assert!(Arc::ptr_eq(&catalog.0, &cloned.0));
        assert!(!catalog.is_empty());
        assert_eq!(cloned.draft(), draft);

        draft.items.clear();
        let error = GameplayCatalog::try_from(draft).unwrap_err().to_string();
        assert!(error.contains("quest \"relay\" required_item"));
        assert!(error.contains("missing record \"relay\""));

        let mut next = catalog.draft();
        next.dialogues.get_mut("briefing").unwrap().next = Some("relay".into());
        let error = GameplayCatalog::try_from(next).unwrap_err().to_string();
        assert!(error.contains("dialogue \"briefing\" next"));
        Ok(())
    }

    #[test]
    fn dialogue_choices_reject_invalid_labels_duplicate_ids_and_oversized_lists() {
        let choice = CatalogDialogueChoice {
            id: "help".into(),
            label: "Help".into(),
            next: "engineer".into(),
        };
        let mut draft = CatalogDraft {
            dialogues: [(
                "engineer".into(),
                CatalogDialogue {
                    choices: vec![choice.clone(); 2],
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let error = GameplayCatalog::try_from(draft.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains("duplicate ID"));
        draft.dialogues.get_mut("engineer").unwrap().choices = vec![CatalogDialogueChoice {
            label: " ".into(),
            ..choice.clone()
        }];
        let error = GameplayCatalog::try_from(draft.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains("needs a label"));
        draft.dialogues.get_mut("engineer").unwrap().choices =
            vec![choice; MAX_DIALOGUE_CHOICES + 1];
        let error = GameplayCatalog::try_from(draft.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains("limited to 8 choices"));
    }

    #[test]
    fn quest_stages_validate_ids_signals_and_typed_item_links() -> Result<(), CatalogError> {
        let stage = CatalogQuestStage {
            id: "install".into(),
            signal: "install-fuse".into(),
            objective: "Install the new fuse.".into(),
            required_item: Some("fuse".into()),
        };
        let mut draft = CatalogDraft {
            items: [("fuse".into(), CatalogItem::default())].into(),
            quests: [(
                "repair".into(),
                CatalogQuest {
                    stages: vec![stage.clone()],
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let catalog = GameplayCatalog::try_from(draft.clone())?;
        assert_eq!(
            catalog.quests()["repair"].stages,
            std::slice::from_ref(&stage)
        );
        draft.items.clear();
        let error = GameplayCatalog::try_from(draft).unwrap_err().to_string();
        assert!(
            error.contains("stage \"install\" required_item references missing record \"fuse\"")
        );
        let mut draft = catalog.draft();
        draft.quests.get_mut("repair").unwrap().stages.push(stage);
        assert!(
            GameplayCatalog::try_from(draft)
                .unwrap_err()
                .to_string()
                .contains("duplicate ID")
        );
        let mut draft = catalog.draft();
        draft.quests.get_mut("repair").unwrap().stages[0].signal = "Invalid".into();
        assert!(
            GameplayCatalog::try_from(draft)
                .unwrap_err()
                .to_string()
                .contains("stage \"install\" signal")
        );
        Ok(())
    }

    #[test]
    fn gameplay_catalog_validates_utf8_limits_and_line_breaks() -> Result<(), CatalogError> {
        let mut draft = CatalogDraft::default();
        draft.items.insert(
            "relay".into(),
            CatalogItem {
                name: "é".repeat(64),
                description: "Étape 1\nÉtape 2\r\n再開".into(),
            },
        );
        GameplayCatalog::try_from(draft.clone())?;
        let item = draft.items.get_mut("relay").unwrap();
        item.name.push('é');
        let error = GameplayCatalog::try_from(draft.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains("item \"relay\" name: text exceeds 128 UTF-8 bytes"));
        draft.items.get_mut("relay").unwrap().name = "Line\nName".into();
        let error = GameplayCatalog::try_from(draft.clone())
            .unwrap_err()
            .to_string();
        assert!(error.contains("U+000A"));
        let item = draft.items.get_mut("relay").unwrap();
        item.name = "Relay".into();
        item.description = "Before\0after".into();
        let error = GameplayCatalog::try_from(draft).unwrap_err().to_string();
        assert!(error.contains("item \"relay\" description"));
        assert!(error.contains("U+0000"));
        Ok(())
    }

    #[test]
    fn gameplay_catalog_bounds_the_total_across_record_types() -> Result<(), CatalogError> {
        let mut draft = CatalogDraft {
            items: (0..MAX_CATALOG_RECORDS)
                .map(|index| (format!("item-{index}"), CatalogItem::default()))
                .collect(),
            ..CatalogDraft::default()
        };
        GameplayCatalog::try_from(draft.clone())?;
        draft.quests.insert("relay".into(), CatalogQuest::default());
        assert_eq!(
            GameplayCatalog::try_from(draft).unwrap_err(),
            CatalogError(record_limit())
        );
        Ok(())
    }
}
