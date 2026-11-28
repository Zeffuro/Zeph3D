use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::Document;

const VERSION: u32 = 1;
const MAX_PROJECTS: usize = 12;
const MAX_BYTES: u64 = 256 * 1024;
const FILE: &str = "recent-projects.json";
const LOCK: &str = "recent-projects.lock";
const LAST_CREATION_FILE: &str = "last-project-creation.json";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecentProject {
    pub(super) path: PathBuf,
    pub(super) title: String,
    target: PathBuf,
    root: PathBuf,
}

impl RecentProject {
    fn new(document: &Document, title: &str) -> Self {
        Self {
            path: document.path().to_owned(),
            title: title.into(),
            target: document.source_path().to_owned(),
            root: document.project_root_identity().to_owned(),
        }
    }

    fn same_opening(&self, other: &Self) -> bool {
        self.root == other.root && self.target == other.target
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn is_missing(&self) -> bool {
        match fs::metadata(&self.path) {
            Ok(metadata) => !metadata.is_file(),
            Err(error) => {
                matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct History {
    version: u32,
    projects: Vec<RecentProject>,
}

pub(super) struct RecentProjects {
    directory: Option<PathBuf>,
    projects: Vec<RecentProject>,
    session_creation_parent: Option<PathBuf>,
    warning: Option<String>,
}

impl RecentProjects {
    #[cfg(feature = "wasm")]
    pub(super) fn state_directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub(super) fn load(directory: Option<PathBuf>) -> Self {
        let mut history = Self {
            directory,
            projects: Vec::new(),
            session_creation_parent: None,
            warning: None,
        };
        if let Some(directory) = &history.directory {
            match read(directory) {
                Ok(projects) => history.projects = projects,
                Err(error) => history.warning = Some(format!("Read recent projects: {error:#}")),
            }
        }
        history
    }

    pub(super) fn projects(&self) -> &[RecentProject] {
        &self.projects
    }

    pub(super) fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub(super) fn new_project_parent(&self) -> Option<PathBuf> {
        self.session_creation_parent
            .clone()
            .or_else(|| {
                let path = self.directory.as_ref()?.join(LAST_CREATION_FILE);
                let file = File::open(path).ok()?;
                let bytes = read_bounded(file).ok()?;
                serde_json::from_slice(&bytes).ok()
            })
            .filter(|path| path.is_absolute() && path.is_dir() && path.to_str().is_some())
    }

    pub(super) fn record_creation(&mut self, document: &Document) {
        let Some(parent) = document.root().parent() else {
            return;
        };
        let stored = self.directory.as_ref().is_some_and(|directory| {
            fs::create_dir_all(directory).is_ok()
                && write_state(directory, LAST_CREATION_FILE, parent).is_ok()
        });
        self.session_creation_parent = (!stored).then(|| parent.to_owned());
    }

    pub(super) fn record(&mut self, document: &Document, title: &str) {
        if [
            document.path(),
            document.source_path(),
            document.project_root_identity(),
        ]
        .iter()
        .any(|path| path.to_str().is_none())
        {
            self.warning = Some("This project path cannot be stored as UTF-8".into());
            return;
        }
        let current = RecentProject::new(document, title);
        self.update(|projects| {
            projects.retain(|entry| !entry.same_opening(&current) && entry.path != current.path);
            projects.insert(0, current.clone());
            projects.truncate(MAX_PROJECTS);
        });
    }

    pub(super) fn remove_missing(&mut self) {
        self.update(|projects| {
            projects.retain(|entry| !entry.is_missing());
        });
    }

    fn update(&mut self, change: impl Fn(&mut Vec<RecentProject>)) {
        if let Some(directory) = &self.directory {
            match update_disk(directory, &change) {
                Ok(projects) => {
                    self.projects = projects;
                    self.warning = None;
                    return;
                }
                Err(error) => self.warning = Some(format!("Store recent projects: {error:#}")),
            }
        }
        change(&mut self.projects);
    }
}

fn read(directory: &Path) -> Result<Vec<RecentProject>> {
    let path = directory.join(FILE);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    let bytes = read_bounded(file).context("read recent project list")?;
    let history: History = serde_json::from_slice(&bytes).context("invalid recent project list")?;
    ensure!(
        history.version == VERSION,
        "unsupported recent project list version"
    );
    ensure!(
        history.projects.len() <= MAX_PROJECTS
            && history.projects.iter().all(|entry| {
                entry.path.is_absolute() && entry.root.is_absolute() && entry.target.is_absolute()
            }),
        "invalid recent project entries"
    );
    Ok(history.projects)
}

fn update_disk(
    directory: &Path,
    change: &impl Fn(&mut Vec<RecentProject>),
) -> Result<Vec<RecentProject>> {
    fs::create_dir_all(directory).context("create editor state directory")?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(LOCK))
        .context("open recent project lock")?;
    lock.lock().context("lock recent projects")?;
    let mut projects = read(directory)?;
    let before = projects.clone();
    change(&mut projects);
    if projects != before {
        write_state(
            directory,
            FILE,
            &History {
                version: VERSION,
                projects: projects.clone(),
            },
        )
        .context("replace recent project list")?;
    }
    Ok(projects)
}

fn read_bounded(file: File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "editor state is too large");
    Ok(bytes)
}

fn write_state(directory: &Path, name: &str, value: &(impl Serialize + ?Sized)) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "editor state is too large");
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(directory.join(name))
        .map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn default_state_directory() -> Option<PathBuf> {
    let absolute_env = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if cfg!(target_os = "windows") {
        absolute_env("LOCALAPPDATA").map(|path| path.join("Zeph3D"))
    } else if cfg!(target_os = "macos") {
        absolute_env("HOME").map(|path| path.join("Library/Application Support/Zeph3D"))
    } else {
        absolute_env("XDG_STATE_HOME")
            .or_else(|| absolute_env("HOME").map(|path| path.join(".local/state")))
            .map(|path| path.join("zeph3d"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
    }"#;

    fn document(root: &Path, name: &str) -> Result<Document> {
        let path = root.join(name);
        fs::write(&path, MANIFEST)?;
        Ok(Document::load(&path)?.0)
    }

    #[test]
    fn stale_instances_merge_distinct_opens_and_keep_the_latest_twelve() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let state = directory.path().join("state");
        let mut first = RecentProjects::load(Some(state.clone()));
        let mut second = RecentProjects::load(Some(state.clone()));
        for index in 0..15 {
            let doc = document(directory.path(), &format!("{index}.json"))?;
            let history = if index % 2 == 0 {
                &mut first
            } else {
                &mut second
            };
            history.record(&doc, &index.to_string());
            assert!(history.warning().is_none());
        }
        let actual = RecentProjects::load(Some(state.clone()));
        let titles: Vec<_> = actual
            .projects()
            .iter()
            .map(|project| project.title.as_str())
            .collect();
        assert_eq!(
            titles,
            [
                "14", "13", "12", "11", "10", "9", "8", "7", "6", "5", "4", "3"
            ]
        );
        Ok(())
    }

    #[test]
    fn broken_history_keeps_the_file_and_provides_a_session_list() -> Result<()> {
        let state = tempfile::tempdir()?;
        let path = state.path().join(FILE);
        fs::write(&path, b"incomplete local state")?;
        let mut history = RecentProjects::load(Some(state.path().to_owned()));
        assert!(history.warning().is_some());
        history.record(&document(state.path(), "project.json")?, "Available");
        assert_eq!(history.projects()[0].title, "Available");
        assert!(history.warning().is_some());
        assert_eq!(fs::read(&path)?, b"incomplete local state");
        Ok(())
    }

    #[test]
    fn missing_or_invalid_last_creation_parent_is_ignored() -> Result<()> {
        let state = tempfile::tempdir()?;
        let history = RecentProjects::load(Some(state.path().to_owned()));
        for path in [
            PathBuf::from("relative"),
            state.path().join("missing"),
            state.path().join(LAST_CREATION_FILE),
        ] {
            write_state(state.path(), LAST_CREATION_FILE, &path)?;
            assert_eq!(history.new_project_parent(), None);
        }
        Ok(())
    }
}
