use std::{
    collections::{BTreeMap, btree_map::Entry},
    fmt,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    marker::PhantomData,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, Visitor},
};

use super::{
    exporter::{Preset, validate_preset_name},
    viewport::ResolutionMode,
};

const FILE: &str = ".zeph-editor-preferences.json";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: usize = 64 * 1024;
pub(super) const DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS: u16 = 500;
const MAX_SCRIPT_DIAGNOSTIC_DELAY_MS: u16 = 2000;

fn default_bracket_colors(enabled: &bool) -> bool {
    *enabled
}

fn default_script_diagnostic_delay(delay_ms: &u16) -> bool {
    *delay_ms == DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ConsoleTimestamps {
    #[default]
    WallClock,
    Elapsed,
}

impl ConsoleTimestamps {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct Values {
    pub viewport_anti_aliasing: String,
    pub viewport_resolution: ResolutionMode,
    pub construction_grid: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_scene_rmb_cursor: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub save_before_play: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lightweight_preview: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_indexed_drag: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_asset_drop_preview: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_asset_thumbnails: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ask_mesh_textures: bool,
    #[serde(skip_serializing_if = "ConsoleTimestamps::is_default")]
    pub console_timestamps: ConsoleTimestamps,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub search_double_shift: bool,
    #[serde(skip_serializing_if = "default_script_diagnostic_delay")]
    pub script_diagnostic_delay_ms: u16,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rust_incremental: bool,
    #[serde(skip_serializing_if = "default_bracket_colors")]
    pub script_bracket_colors: bool,
    #[serde(skip_serializing_if = "super::appearance::Settings::is_default")]
    pub appearance: super::appearance::Settings,
    #[serde(deserialize_with = "unique_map")]
    pub enabled_extensions: BTreeMap<String, bool>,
    #[serde(
        deserialize_with = "unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub export_presets: BTreeMap<String, Preset>,
}

impl Default for Values {
    fn default() -> Self {
        Self {
            viewport_anti_aliasing: "off".to_owned(),
            viewport_resolution: ResolutionMode::default(),
            construction_grid: true,
            hide_scene_rmb_cursor: false,
            save_before_play: false,
            lightweight_preview: false,
            fast_indexed_drag: None,
            hide_asset_drop_preview: false,
            hide_asset_thumbnails: false,
            ask_mesh_textures: false,
            console_timestamps: ConsoleTimestamps::default(),
            search_double_shift: false,
            script_diagnostic_delay_ms: DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS,
            rust_incremental: false,
            script_bracket_colors: true,
            appearance: Default::default(),
            enabled_extensions: BTreeMap::new(),
            export_presets: BTreeMap::new(),
        }
    }
}

impl Values {
    pub fn fast_indexed_drag(&self) -> bool {
        self.fast_indexed_drag.unwrap_or(self.lightweight_preview)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.viewport_anti_aliasing
                .parse::<zeph_rhi::AntiAliasing>()
                .is_ok(),
            "Unsupported viewport anti-aliasing setting"
        );
        ensure!(
            self.script_diagnostic_delay_ms <= MAX_SCRIPT_DIAGNOSTIC_DELAY_MS,
            "Script diagnostics delay must be 0–{MAX_SCRIPT_DIAGNOSTIC_DELAY_MS} ms"
        );
        for name in self.export_presets.keys() {
            validate_preset_name(name)?;
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct Document {
    version: u32,
    #[serde(flatten)]
    values: Values,
    #[serde(flatten, deserialize_with = "unique_map")]
    extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: VERSION,
            values: Values::default(),
            extra: BTreeMap::new(),
        }
    }
}

impl Document {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let document: Self = serde_json::from_slice(bytes).context("Read workspace preferences")?;
        ensure!(
            document.version == VERSION,
            "Unsupported workspace preferences version {}",
            document.version
        );
        document.values.validate()?;
        Ok(document)
    }
}

pub(super) fn unique_map<'de, D, V>(deserializer: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct UniqueMap<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for UniqueMap<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object with unique keys")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut source: A) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while let Some((key, value)) = source.next_entry::<String, V>()? {
                match entries.entry(key) {
                    Entry::Vacant(entry) => {
                        entry.insert(value);
                    }
                    Entry::Occupied(entry) => {
                        return Err(de::Error::custom(format!(
                            "duplicate key {:?}",
                            entry.key()
                        )));
                    }
                }
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(UniqueMap(PhantomData))
}

#[derive(PartialEq)]
enum Source {
    Missing,
    Present(Vec<u8>),
}

impl Source {
    fn read(path: &Path) -> Result<Self> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::Missing),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            metadata.is_file(),
            "Workspace preferences must be a regular file"
        );
        ensure!(
            metadata.len() <= MAX_FILE_BYTES as u64,
            "Workspace preferences file is too large"
        );
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_FILE_BYTES,
            "Workspace preferences file is too large"
        );
        Ok(Self::Present(bytes))
    }
}

pub(super) struct Preferences {
    path: PathBuf,
    current: Document,
    source: Option<Source>,
    needs_reset: bool,
}

impl Preferences {
    pub fn load(root: &Path) -> (Self, Option<anyhow::Error>) {
        let path = root.join(FILE);
        let (source, document) = match Source::read(&path) {
            Ok(source) => {
                let document = match &source {
                    Source::Missing => Ok(Document::default()),
                    Source::Present(bytes) => Document::parse(bytes),
                };
                (Some(source), document)
            }
            Err(error) => (None, Err(error)),
        };
        let (current, error) = match document {
            Ok(current) => (current, None),
            Err(error) => (
                Document::default(),
                Some(error.context(format!("Load {}", path.display()))),
            ),
        };
        (
            Self {
                path,
                current,
                source,
                needs_reset: error.is_some(),
            },
            error,
        )
    }

    pub fn current(&self) -> &Values {
        &self.current.values
    }

    pub fn apply(&mut self, values: Values) -> Result<()> {
        if values == *self.current() {
            return Ok(());
        }
        ensure!(
            !self.needs_reset,
            "Reset invalid workspace preferences before applying changes"
        );
        self.save(values)
    }

    pub fn reset(&mut self, values: Values) -> Result<()> {
        if !self.needs_reset && values == *self.current() {
            return Ok(());
        }
        self.save(values)
    }

    fn save(&mut self, values: Values) -> Result<()> {
        values.validate()?;
        let original = self
            .source
            .as_ref()
            .context("Workspace preferences could not be read safely")?;
        let candidate = Document {
            version: VERSION,
            values,
            extra: self.current.extra.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&candidate)?;
        bytes.push(b'\n');
        ensure!(
            bytes.len() <= MAX_FILE_BYTES,
            "Workspace preferences file is too large"
        );
        let parent = self
            .path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        let current = Source::read(&self.path)
            .with_context(|| format!("Check workspace preferences {}", self.path.display()))?;
        ensure!(
            &current == original,
            "Workspace preferences changed on disk"
        );
        match current {
            Source::Missing => file.persist_noclobber(&self.path),
            Source::Present(_) => file.persist(&self.path),
        }
        .with_context(|| format!("Install workspace preferences {}", self.path.display()))?;
        self.current = candidate;
        self.source = Some(Source::Present(bytes));
        self.needs_reset = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
