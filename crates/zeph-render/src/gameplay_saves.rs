use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_gameplay::GAME_VARIABLE_PREFIX;
use zeph_scene::Runtime;
use zeph_streamline::Uuid;
use zeph_ui::{Layer, WidgetId};

use crate::{GameplayItems, GameplayValue, Project, valid_gameplay_name};

const FORMAT_VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = (32 * crate::MAX_GAMEPLAY_ITEMS_JSON_BYTES + 4096) as u64;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameplaySaveSettings {
    pub version: u32,
    pub slots: Vec<String>,
    pub variables: Vec<String>,
}

impl GameplaySaveSettings {
    pub const MAX_SLOTS: usize = 32;

    pub(crate) fn validate(&self, declarations: &BTreeMap<String, GameplayValue>) -> Result<()> {
        ensure!(self.version != 0, "gameplay save version must be positive");
        ensure!(
            (1..=Self::MAX_SLOTS).contains(&self.slots.len()),
            "gameplay saves require 1 to {} slots",
            Self::MAX_SLOTS
        );
        let mut slots = HashSet::new();
        for slot in &self.slots {
            ensure!(valid_slot(slot), "invalid gameplay save slot {slot:?}");
            ensure!(slots.insert(slot), "duplicate gameplay save slot {slot:?}");
        }
        ensure!(
            !self.variables.is_empty(),
            "gameplay saves require at least one game variable"
        );
        let mut variables = HashSet::new();
        for name in &self.variables {
            ensure!(
                declarations.contains_key(name),
                "gameplay saves require declared game variable {name:?}"
            );
            ensure!(
                variables.insert(name),
                "duplicate gameplay save variable {name:?}"
            );
        }
        Ok(())
    }

    fn require_slot(&self, slot: &str) -> Result<()> {
        ensure!(
            self.slots.iter().any(|declared| declared == slot),
            "undefined gameplay save slot {slot:?}"
        );
        Ok(())
    }
}

impl Project {
    pub fn gameplay_saves(&self) -> Option<&GameplaySaveSettings> {
        self.gameplay_saves.as_ref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveSlotAction<'a> {
    Save(&'a str),
    Load(&'a str),
}

impl<'a> SaveSlotAction<'a> {
    pub(crate) const PREFIX: &str = "save_slot/";

    pub fn from_id(id: &'a str) -> Option<Self> {
        let (operation, slot) = id.strip_prefix(Self::PREFIX)?.split_once('/')?;
        if !valid_slot(slot) {
            return None;
        }
        match operation {
            "save" => Some(Self::Save(slot)),
            "load" => Some(Self::Load(slot)),
            _ => None,
        }
    }

    pub const fn available_on(self, layer: Layer) -> bool {
        matches!(layer, Layer::Pause | Layer::Named(_))
    }

    pub fn active(id: &'a str, source: Layer, current: Layer) -> Option<Self> {
        let action = Self::from_id(id)?;
        (source == current && action.available_on(source)).then_some(action)
    }

    pub const fn slot(self) -> &'a str {
        match self {
            Self::Save(slot) | Self::Load(slot) => slot,
        }
    }
}

fn valid_slot(slot: &str) -> bool {
    valid_gameplay_name(slot.as_bytes())
        && !matches!(slot, "con" | "prn" | "aux" | "nul")
        && !matches!(
            slot.as_bytes(),
            [b'c', b'o', b'm', b'0'..=b'9'] | [b'l', b'p', b't', b'0'..=b'9']
        )
}

pub(crate) fn validate_action(
    settings: Option<&GameplaySaveSettings>,
    widget: WidgetId,
    layer: Layer,
    id: &AssetId,
) -> Result<()> {
    let action = SaveSlotAction::from_id(id.as_str())
        .with_context(|| format!("widget {widget} has invalid gameplay save action {id}"))?;
    ensure!(
        action.available_on(layer),
        "widget {widget} action {id} requires Pause or a named page"
    );
    let settings =
        settings.with_context(|| format!("widget {widget} action {id} requires gameplay saves"))?;
    settings
        .require_slot(action.slot())
        .with_context(|| format!("widget {widget} action {id}"))
}

pub(crate) fn apply(
    runtime: &mut Runtime,
    project: &Project,
    root: &Path,
    action: SaveSlotAction<'_>,
) -> Result<()> {
    let settings = project
        .gameplay_saves()
        .context("gameplay saves are disabled")?;
    let project_id = project
        .project_id()
        .context("gameplay saves require a stable project_id")?;
    let slot = action.slot();
    settings.require_slot(slot)?;
    let directory = root.join(project_id.to_string());
    let file = directory.join(format!("{slot}.json"));
    let result = match action {
        SaveSlotAction::Save(_) => {
            let live = runtime
                .gameplay_values()
                .context("scene has no gameplay variables")?;
            let mut variables = BTreeMap::new();
            for name in &settings.variables {
                let value = live
                    .get(&format!("{GAME_VARIABLE_PREFIX}{name}"))
                    .with_context(|| format!("scene has no game variable {name:?}"))?;
                validate_value(project, name, value)?;
                variables.insert(name.clone(), SavedValue::from(value));
            }
            save(
                &directory,
                &file,
                &SaveFile {
                    format_version: FORMAT_VERSION,
                    version: settings.version,
                    project_id,
                    variables,
                },
            )
        }
        SaveSlotAction::Load(_) => {
            let saved = read(&directory, &file)
                .with_context(|| format!("read gameplay save slot {slot:?}"))?;
            ensure!(
                saved.format_version == FORMAT_VERSION && saved.version == settings.version,
                "incompatible gameplay save version in slot {slot:?}"
            );
            ensure!(
                saved.project_id == project_id,
                "slot {slot:?} belongs to a different project"
            );
            ensure!(
                saved.variables.len() == settings.variables.len()
                    && settings
                        .variables
                        .iter()
                        .all(|name| saved.variables.contains_key(name)),
                "slot {slot:?} does not match the configured gameplay save variables"
            );
            let mut values = BTreeMap::new();
            for (name, saved) in saved.variables {
                let value = GameplayValue::try_from(saved)
                    .map_err(anyhow::Error::msg)
                    .with_context(|| format!("invalid saved game variable {name:?}"))?;
                validate_value(project, &name, &value)?;
                values.insert(name, value);
            }
            runtime.restore_gameplay_variables(values)
        }
    };
    result.with_context(|| format!("gameplay save slot {slot:?}"))
}

fn validate_value(project: &Project, name: &str, value: &GameplayValue) -> Result<()> {
    ensure!(
        value.is_valid()
            && project
                .game_variables()
                .get(name)
                .is_some_and(|declared| declared.type_label() == value.type_label()),
        "incompatible game variable {name:?}"
    );
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SaveFile {
    format_version: u32,
    version: u32,
    project_id: Uuid,
    #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")]
    variables: BTreeMap<String, SavedValue>,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum SavedValue {
    Integer(i32),
    // Retain the exact IEEE-754 representation across JSON parsers.
    Number(u64),
    Toggle(bool),
    Text(String),
    Items(GameplayItems),
}

impl From<&GameplayValue> for SavedValue {
    fn from(value: &GameplayValue) -> Self {
        match value {
            GameplayValue::Integer(value) => Self::Integer(*value),
            GameplayValue::Number(value) => Self::Number(value.get().to_bits()),
            GameplayValue::Toggle(value) => Self::Toggle(*value),
            GameplayValue::Text(value) => Self::Text(value.clone()),
            GameplayValue::Items(value) => Self::Items(value.clone()),
        }
    }
}

impl TryFrom<SavedValue> for GameplayValue {
    type Error = &'static str;

    fn try_from(value: SavedValue) -> std::result::Result<Self, Self::Error> {
        Ok(match value {
            SavedValue::Integer(value) => Self::Integer(value),
            SavedValue::Number(bits) => Self::Number(f64::from_bits(bits).try_into()?),
            SavedValue::Toggle(value) => Self::Toggle(value),
            SavedValue::Text(value) => Self::Text(value),
            SavedValue::Items(value) => Self::Items(value),
        })
    }
}

fn require_directory(directory: &Path) -> Result<()> {
    ensure!(
        directory.symlink_metadata()?.is_dir(),
        "gameplay save namespace must be a directory"
    );
    Ok(())
}

fn save(directory: &Path, file: &Path, saved: &SaveFile) -> Result<()> {
    fs::create_dir_all(directory)?;
    require_directory(directory)?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    let mut writer = BufWriter::new(staged.as_file_mut());
    serde_json::to_writer(&mut writer, saved)?;
    writer.flush()?;
    drop(writer);
    ensure!(
        staged.as_file().metadata()?.len() <= MAX_FILE_BYTES,
        "gameplay save is too large"
    );
    staged.as_file().sync_all()?;
    staged.persist(file).map_err(|error| error.error)?;
    Ok(())
}

fn read(directory: &Path, file: &Path) -> Result<SaveFile> {
    require_directory(directory)?;
    let metadata = file.symlink_metadata()?;
    ensure!(metadata.is_file(), "gameplay save must be a regular file");
    ensure!(
        metadata.len() <= MAX_FILE_BYTES,
        "gameplay save is too large"
    );
    let mut contents = Vec::new();
    File::open(file)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut contents)?;
    ensure!(
        contents.len() as u64 <= MAX_FILE_BYTES,
        "gameplay save is too large"
    );
    serde_json::from_slice(&contents).context("invalid gameplay save data")
}

#[cfg(test)]
mod tests;
