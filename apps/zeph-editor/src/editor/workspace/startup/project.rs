use std::{
    ffi::OsString,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::json;
use zeph_render::{PROJECT_MANIFEST, SceneDocuments, editing::EditSession};

use super::Document;
use crate::editor::keymap::consume_plain_enter_press;

mod character_starter;
mod paper_grove;
mod templates;
mod top_down_starter;

const GITIGNORE: &str = "/target/\n\
**/.zeph-editor-layout.json\n\
**/.zeph-editor-keymap.json\n\
**/.zeph-editor-preferences.json\n\
**/*.zeph-editor-draft\n\
**/.zeph-runtime-locations.lock\n";

#[derive(Default)]
pub(in crate::editor::workspace) struct NewProject {
    name: String,
    folder: String,
    suggested_parent: Option<PathBuf>,
    template: Template,
    character_jump_enabled: bool,
    git: bool,
    #[cfg(windows)]
    browse_error: Option<String>,
}

#[derive(Clone, Copy, Default)]
enum Template {
    #[default]
    Blank,
    Blank2d,
    TopDown2d,
    PaperGrove,
    Character {
        jump_enabled: bool,
    },
}

impl NewProject {
    pub fn in_parent(parent: Option<PathBuf>) -> Self {
        let mut draft = Self {
            name: "My Project".into(),
            suggested_parent: parent.or_else(default_project_parent),
            ..Self::default()
        };
        draft.refresh_suggested_folder();
        draft
    }

    pub fn choose_paper_grove(&mut self) {
        self.choose_template(Template::PaperGrove);
    }

    fn choose_template(&mut self, mut template: Template) {
        if let Template::Character { jump_enabled } = self.template {
            self.character_jump_enabled = jump_enabled;
        }
        if let Template::Character { jump_enabled } = &mut template {
            *jump_enabled = self.character_jump_enabled;
        }
        self.template = template;
    }

    #[cfg(test)]
    pub fn test_draft(name: &str, folder: &Path) -> Self {
        Self {
            name: name.into(),
            folder: folder.display().to_string(),
            ..Self::default()
        }
    }

    pub fn fields(&mut self, ui: &mut egui::Ui, error: &mut Option<String>) -> bool {
        let height = ui
            .available_height()
            .min(ui.ctx().content_rect().height() - 112.0);
        egui::ScrollArea::vertical()
            .id_salt("new-project-fields")
            .auto_shrink([false, true])
            .max_height((height - 68.0).max(96.0))
            .show(ui, |ui| self.show_fields(ui, error))
            .inner
    }

    fn show_fields(&mut self, ui: &mut egui::Ui, error: &mut Option<String>) -> bool {
        let focused = ui.memory(|memory| memory.focused());
        let name = ui.label("Project name");
        let name = ui
            .add(
                egui::TextEdit::singleline(&mut self.name)
                    .desired_width(f32::INFINITY)
                    .hint_text("Enter a name"),
            )
            .labelled_by(name.id);
        if name.changed() {
            self.refresh_suggested_folder();
            *error = None;
        }
        ui.add_space(6.0);
        let folder = ui
            .horizontal(|ui| {
                let label = ui.label("Project folder");
                #[cfg(windows)]
                if ui
                    .button("Browse…")
                    .on_hover_text("Choose an existing parent folder")
                    .clicked()
                {
                    let initial = path_from_field(&self.folder)
                        .and_then(Path::parent)
                        .and_then(|path| path.ancestors().find(|ancestor| ancestor.is_dir()));
                    match crate::platform::browse_project_parent(initial) {
                        Ok(Some(parent)) if parent.to_str().is_some() => {
                            self.use_parent(parent);
                            self.browse_error = None;
                            *error = None;
                        }
                        Ok(Some(_)) => {
                            self.browse_error = Some("Choose a folder with a Unicode path.".into());
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.browse_error = Some(format!("Choose project folder: {error:#}"))
                        }
                    }
                }
                label
            })
            .inner;
        let path = egui::TextEdit::singleline(&mut self.folder)
            .desired_width(f32::INFINITY)
            .hint_text("Full path to a new folder")
            .show(ui);
        let clipped = path.galley.size().x > path.text_clip_rect.width();
        let folder = path.response.response.labelled_by(folder.id);
        let folder = if clipped {
            folder.on_hover_text(self.folder.as_str())
        } else {
            folder
        };
        if folder.changed() {
            self.keep_explicit_folder();
            #[cfg(windows)]
            {
                self.browse_error = None;
            }
            *error = None;
        }
        if self.suggested_parent.is_some() {
            ui.weak("Folder follows the project name.");
        } else if let Some(parent) = path_from_field(&self.folder)
            .filter(|path| path.is_absolute())
            .and_then(Path::parent)
            && ui.link("Use project name for folder").clicked()
        {
            self.use_parent(parent.to_owned());
            *error = None;
        }
        if clipped && let Some(name) = path_from_field(&self.folder).and_then(Path::file_name) {
            let caption = format!("Creates folder “{}”", name.to_string_lossy());
            ui.add(egui::Label::new(egui::RichText::new(&caption).weak()).truncate())
                .on_hover_text(caption);
        }
        #[cfg(windows)]
        if let Some(error) = &self.browse_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_space(6.0);
        templates::select(ui, self);
        ui.add_space(6.0);
        ui.checkbox(&mut self.git, "Initialize a local Git repository");
        if let Some(message) = self.field_error() {
            ui.weak(message);
        }
        let submitted_field = [name, folder]
            .into_iter()
            .any(|field| focused == Some(field.id) && field.lost_focus());
        submitted_field && ui.input_mut(|input| consume_plain_enter_press(&mut input.events))
    }

    pub fn ready(&self) -> bool {
        self.field_error().is_none()
    }

    fn refresh_suggested_folder(&mut self) {
        if let Some(parent) = &self.suggested_parent {
            let name = suggested_folder(&self.name);
            let first = parent.join(&name);
            let folder = std::iter::once(first.clone())
                .chain((2..=100).map(|suffix| parent.join(format!("{name} {suffix}"))))
                .find(|path| path.symlink_metadata().is_err())
                .unwrap_or(first);
            self.folder = folder.display().to_string();
        }
    }

    fn use_parent(&mut self, parent: PathBuf) {
        self.suggested_parent = Some(parent);
        self.refresh_suggested_folder();
    }

    fn keep_explicit_folder(&mut self) {
        self.suggested_parent = None;
    }

    fn field_error(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() {
            return Some("Enter a project name.");
        }
        let folder = path_from_field(&self.folder);
        if !folder.is_some_and(Path::is_absolute) {
            return Some("Enter the full path to a new project folder.");
        }
        #[cfg(windows)]
        if folder.is_some_and(windows_normalizes_folder_path) {
            return Some("Folder names cannot end in a space or period.");
        }
        None
    }

    pub fn create(&self) -> Result<(Document, EditSession)> {
        self.create_after(|| Ok(()))
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(!self.name.trim().is_empty(), "Enter a project name");
        let folder = path_from_field(&self.folder).context("Enter a new project folder")?;
        Destination::resolve(folder).map(drop)
    }

    pub fn create_after(
        &self,
        before_install: impl FnOnce() -> Result<()>,
    ) -> Result<(Document, EditSession)> {
        let folder = path_from_field(&self.folder).context("Enter a new project folder")?;
        create_project(self.name.trim(), folder, self.template, |stage| {
            if self.git {
                initialize_git(stage)?;
            }
            before_install()
        })
    }
}

#[cfg(windows)]
fn windows_normalizes_folder_path(folder: &Path) -> bool {
    use std::path::Component;

    let mut parts = folder.components();
    !matches!(parts.next(), Some(Component::Prefix(prefix)) if prefix.kind().is_verbatim())
        && parts.any(|part| {
            matches!(part, Component::Normal(name) if name.to_string_lossy().ends_with([' ', '.']))
        })
}

fn default_project_parent() -> Option<PathBuf> {
    std::env::home_dir()
        .filter(|path| path.is_absolute() && path.is_dir() && path.to_str().is_some())
        .map(|path| path.join("Zeph3D Projects"))
}

fn suggested_folder(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|value| {
            if value.is_control() || "<>:\"/\\|?*".contains(value) {
                '_'
            } else {
                value
            }
        })
        .collect();
    let safe = safe.trim_matches([' ', '.']);
    if safe.is_empty() {
        "New Project".into()
    } else {
        let stem = safe.split('.').next().unwrap_or_default().trim_end();
        let upper = stem.to_ascii_uppercase();
        if matches!(upper.as_str(), "AUX" | "CON" | "NUL" | "PRN")
            || ["COM", "LPT"].into_iter().any(|prefix| {
                upper.strip_prefix(prefix).is_some_and(|number| {
                    matches!(
                        number,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            })
        {
            format!("_{safe}")
        } else {
            safe.into()
        }
    }
}

pub(in crate::editor::workspace) fn path_from_field(text: &str) -> Option<&Path> {
    let path = text.trim();
    let path = path
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
        .unwrap_or(path);
    (!path.is_empty()).then(|| Path::new(path))
}

struct Destination {
    ancestor: PathBuf,
    missing: Vec<OsString>,
    folder: PathBuf,
}

impl Destination {
    fn resolve(folder: &Path) -> Result<Self> {
        ensure!(
            folder.is_absolute(),
            "Enter the full path to a new project folder"
        );
        #[cfg(windows)]
        ensure!(
            !windows_normalizes_folder_path(folder),
            "Folder names cannot end in a space or period"
        );
        let requested = std::path::absolute(folder)?;
        let filename = requested
            .file_name()
            .context("Choose a name for the folder")?;
        let mut parent = requested
            .parent()
            .context("Choose a folder inside an existing directory")?;
        let mut missing = Vec::new();
        let ancestor = loop {
            match fs::canonicalize(parent) {
                Ok(path) => {
                    ensure!(path.is_dir(), "{} is not a directory", parent.display());
                    break path;
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    missing.push(
                        parent
                            .file_name()
                            .context("Choose a folder on an existing drive")?
                            .to_owned(),
                    );
                    parent = parent
                        .parent()
                        .context("Choose a folder inside an existing directory")?;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("Inspect {}", parent.display()));
                }
            }
        };
        missing.reverse();
        let folder = missing
            .iter()
            .fold(ancestor.clone(), |base, name| base.join(name))
            .join(filename);
        match folder.symlink_metadata() {
            Ok(_) => anyhow::bail!(
                "{} already exists. Choose a new folder.",
                requested.display()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Inspect project destination"),
        }
        Ok(Self {
            ancestor,
            missing,
            folder,
        })
    }

    fn install(&self, stage: &Path) -> Result<()> {
        let mut created = Vec::new();
        let result = (|| {
            let mut parent = self.ancestor.clone();
            for name in &self.missing {
                parent.push(name);
                fs::create_dir(&parent).with_context(|| format!("Create {}", parent.display()))?;
                created.push(parent.clone());
            }
            zeph_fs::install_directory(stage, &self.folder)
                .with_context(|| format!("Create new project folder {}", self.folder.display()))
        })();
        if result.is_err() {
            for path in created.into_iter().rev() {
                let _ = fs::remove_dir(path);
            }
        }
        result
    }
}

fn create_project(
    name: &str,
    folder: &Path,
    template: Template,
    prepare: impl FnOnce(&Path) -> Result<()>,
) -> Result<(Document, EditSession)> {
    ensure!(!name.is_empty(), "Enter a project name");
    let destination = Destination::resolve(folder)?;
    let stage = tempfile::Builder::new()
        .prefix(".zeph-new-project-")
        .tempdir_in(&destination.ancestor)
        .context("Prepare the new project")?;
    let root = stage.path();
    fs::create_dir(root.join("assets"))?;
    fs::create_dir(root.join("source"))?;
    let mut manifest = match template {
        Template::Blank | Template::Blank2d => json!({
            "version": 1,
            "default_scene": "main",
            "scenes": [{
                "id": "main",
                "title": "Main",
                "background": [0.075, 0.095, 0.13],
                "geometry": {"type": "entities", "entities": []}
            }]
        }),
        Template::TopDown2d => top_down_starter::write_files(root)?,
        Template::PaperGrove => paper_grove::write_files(root)?,
        Template::Character { jump_enabled } => character_starter::write_files(root, jump_enabled)?,
    };
    if matches!(template, Template::Blank2d) {
        manifest["scenes"][0]["projection"] = json!("orthographic");
    }
    manifest["project_id"] = json!(zeph_streamline::Uuid::new_v4());
    manifest["title"] = json!(name);
    let mut template = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(template.as_file_mut(), &manifest)?;
    template.flush()?;
    let session =
        EditSession::load_manifest(template.path()).context("Validate project template")?;
    let prepared = session.prepare_manifest(root, Some(&SceneDocuments::default()))?;
    super::super::super::document::install_copy(&root.join(PROJECT_MANIFEST), prepared.bytes())?;
    prepared.commit();
    template.close()?;
    Document::load(root).context("Validate the new project")?;
    prepare(root)?;
    destination.install(root)?;
    let _ = stage.keep();
    if let Ok((document, session)) = Document::load(folder)
        && document.project_root_identity() == destination.folder
    {
        return Ok((document, session));
    }
    Document::load(&destination.folder)
}

fn initialize_git(root: &Path) -> Result<()> {
    let output = super::super::git::command(root)
        .args(["init", "--quiet", "--initial-branch=main", "--template="])
        .output()
        .context("Launch Git. Make sure Git is available on PATH.")?;
    ensure!(
        output.status.success(),
        "Git init failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    fs::write(root.join(".gitignore"), GITIGNORE)?;
    fs::write(root.join(".gitattributes"), "* text=auto\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::workspace::git::repository_label;
    use zeph_render::editing::EditCommand;

    #[test]
    fn new_blank_project_opens_and_never_replaces_an_existing_location() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("Blank 🚀");
        let draft = NewProject {
            name: "Blank 🚀".into(),
            folder: format!("\"{}\"", folder.display()),
            ..Default::default()
        };
        let (document, session) = draft.create()?;
        assert_eq!(document.root(), folder);
        assert_eq!(document.path(), folder.join(PROJECT_MANIFEST));
        assert_eq!(session.project().title, "Blank 🚀");
        assert_eq!(session.inspect().default_scene, "main");
        assert!(session.inspect_scene("main")?.scene.hdr().is_none());
        assert!(session.project().project_id().is_some());
        assert!(session.project().scene_documents().is_split());
        assert!(!session.is_dirty());
        assert!(!folder.join(".git").exists());
        assert!(draft.create().is_err());
        assert_eq!(Document::load(&folder)?.1.project().title, "Blank 🚀");
        let empty = parent.path().join("occupied");
        fs::create_dir(&empty)?;
        assert!(create_project("Example", &empty, Template::Blank, |_| Ok(())).is_err());
        assert_eq!(fs::read_dir(empty)?.count(), 0);
        Ok(())
    }

    #[test]
    fn blank_2d_project_reopens_with_an_empty_xy_entity_scene() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("Blank 2D");
        create_project("Blank 2D", &folder, Template::Blank2d, |_| Ok(()))?;
        let (_, reopened) = Document::load(&folder)?;
        let main = reopened.inspect_scene("main")?;
        assert_eq!(
            main.camera_projection(),
            Some(zeph_render::editing::CameraProjection::Orthographic)
        );
        assert!(main.scene.entities().unwrap().entities.is_empty());
        assert!(main.scene.hdr().is_none());
        Ok(())
    }

    #[test]
    fn repository_setup_failure_keeps_destination_available_for_retry() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("New/Team/Example");
        let result = create_project("Example", &folder, Template::Blank, |stage| {
            fs::create_dir(stage.join(".git"))?;
            anyhow::bail!("Git failed")
        });
        assert_eq!(
            result.err().context("creation must fail")?.to_string(),
            "Git failed"
        );
        assert_eq!(fs::read_dir(parent.path())?.count(), 0);
        create_project("Example", &folder, Template::Blank, |_| Ok(()))?;
        assert!(folder.join(PROJECT_MANIFEST).is_file());
        Ok(())
    }

    #[test]
    fn new_project_split_saves_keep_the_unchanged_scene_and_open_by_exact_path() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("Split example");
        let (mut document, mut session) =
            create_project("Split example", &folder, Template::Blank, |_| Ok(()))?;
        let index = || -> Result<serde_json::Value> {
            Ok(serde_json::from_slice(&fs::read(
                folder.join(PROJECT_MANIFEST),
            )?)?)
        };
        let initial = index()?;
        assert!(initial.get("scenes").is_none());
        let original_scene = initial["scene_files"][0].clone();
        session.execute(EditCommand::CreateScene {
            id: "cave".into(),
            title: "Cave".into(),
        })?;
        document.save(&mut session)?;
        let saved = index()?;
        assert_eq!(saved["scene_files"][0], original_scene);
        assert_eq!(saved["scene_files"][1]["id"], "cave");
        let cave_file = saved["scene_files"][1]["path"].as_str().unwrap();
        assert!(folder.join(cave_file).is_file());
        session.execute(EditCommand::SetSceneTitle {
            scene: "cave".into(),
            title: "Painted Cave".into(),
        })?;
        document.save(&mut session)?;
        let changed = index()?;
        assert_eq!(changed["scene_files"][0], original_scene);
        assert_ne!(changed["scene_files"][1]["path"], cave_file);
        let (_, reopened) = Document::load(&folder.join(PROJECT_MANIFEST))?;
        assert_eq!(reopened.project().scenes[1].title, "Painted Cave");
        assert!(!reopened.is_dirty());
        Ok(())
    }

    #[test]
    fn browse_suggestion_is_one_safe_folder_component() {
        assert_eq!(suggested_folder(" An Actual Game...  "), "An Actual Game");
        assert_eq!(suggested_folder("../My Game: Part 1"), "_My Game_ Part 1");
        assert_eq!(suggested_folder(".."), "New Project");
        assert_eq!(suggested_folder("nul.txt"), "_nul.txt");
        assert_eq!(suggested_folder("LPT²"), "_LPT²");
    }

    #[cfg(windows)]
    #[test]
    fn project_creation_rejects_normalized_windows_folder_aliases() {
        let draft = NewProject::test_draft("Game", Path::new(r"C:\Games\Game."));
        assert!(!draft.ready());
        assert!(draft.validate().unwrap_err().to_string().contains("period"));
        assert!(windows_normalizes_folder_path(Path::new(r"C:\Games \Game")));
        assert!(!windows_normalizes_folder_path(Path::new(
            r"\\?\C:\Games\Game."
        )));
    }

    #[test]
    fn project_creation_folder_follows_the_name_until_edited() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let mut draft = NewProject::in_parent(Some(parent.path().to_owned()));
        assert_eq!(draft.name, "My Project");
        assert_eq!(
            path_from_field(&draft.folder),
            Some(parent.path().join("My Project").as_path())
        );
        assert!(draft.ready());
        assert!(!draft.git);
        let picked = parent.path().join("Picked first");
        fs::create_dir(&picked)?;
        fs::create_dir(picked.join("My Project"))?;
        draft.use_parent(picked.clone());
        assert_eq!(
            path_from_field(&draft.folder),
            Some(picked.join("My Project 2").as_path())
        );
        draft.name = "My Game: Part 1".into();
        draft.refresh_suggested_folder();
        assert_eq!(
            path_from_field(&draft.folder),
            Some(picked.join("My Game_ Part 1").as_path())
        );
        draft.folder = parent.path().join("Custom").display().to_string();
        draft.keep_explicit_folder();
        draft.name = "Renamed".into();
        draft.refresh_suggested_folder();
        assert_eq!(
            path_from_field(&draft.folder),
            Some(parent.path().join("Custom").as_path())
        );
        draft.folder = "relative folder".into();
        assert!(!draft.ready());
        Ok(())
    }

    #[test]
    fn repository_label_supports_linked_worktrees_and_detached_heads() -> Result<()> {
        let root = tempfile::tempdir()?;
        let worktree = root.path().join("worktree");
        let git = root.path().join("repository/.git/worktrees/worktree");
        fs::create_dir_all(worktree.join("project"))?;
        fs::create_dir_all(&git)?;
        let worktree_link = "gitdir: ../repository/.git/worktrees/worktree\n";
        fs::write(worktree.join(".git"), worktree_link)?;
        fs::write(git.join("commondir"), "../..\n")?;
        fs::write(git.join("gitdir"), "../../../../worktree/.git\n")?;
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n")?;
        assert_eq!(repository_label(&worktree).as_deref(), Some("Git (main)"));
        assert_eq!(repository_label(&worktree.join("project")), None);
        let unrelated = root.path().join("unrelated");
        fs::create_dir(&unrelated)?;
        fs::write(unrelated.join(".git"), worktree_link)?;
        assert_eq!(repository_label(&unrelated), None);
        fs::write(git.join("HEAD"), format!("{}\n", "a".repeat(40)))?;
        assert_eq!(
            repository_label(&worktree).as_deref(),
            Some("Git (detached HEAD)")
        );
        Ok(())
    }

    #[test]
    fn project_inside_another_repository_has_no_local_git_badge() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join(".git"))?;
        fs::write(root.path().join(".git/HEAD"), "ref: refs/heads/engine\n")?;
        let project = root.path().join("projects/example");
        fs::create_dir_all(&project)?;
        assert_eq!(repository_label(&project), None);
        fs::create_dir(project.join(".git"))?;
        fs::write(project.join(".git/HEAD"), "ref: refs/heads/game\n")?;
        assert_eq!(repository_label(&project).as_deref(), Some("Git (game)"));
        Ok(())
    }
}
