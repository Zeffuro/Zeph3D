use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
};
use zeph_render::editing::EditSession;
pub(crate) use zeph_render::editing::document::{ProjectDocument as Document, install_copy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveOutcome {
    Unchanged,
    Saved,
}

impl super::Editor {
    pub(super) fn save_all_documents(&mut self) -> Result<SaveOutcome> {
        let scripts = self.save_script_edits().context("Save scripts")?;
        let project = self.save_project()?;
        if scripts == SaveOutcome::Saved || project == SaveOutcome::Saved {
            self.status = "Saved changes".into();
            self.error = None;
            Ok(SaveOutcome::Saved)
        } else {
            Ok(SaveOutcome::Unchanged)
        }
    }

    pub(super) fn save_before_play(&mut self) -> Result<()> {
        if self.session.is_dirty() {
            let document = self.document.as_ref().context("No document is open")?;
            document.check_source().with_context(|| {
                format!(
                    "{} changed on disk. Reopen or save a copy before Play.",
                    document.path().display()
                )
            })?;
        }
        self.save_all_documents().map(|_| ())
    }

    pub(super) fn save_project(&mut self) -> Result<SaveOutcome> {
        let document = self.document.as_mut().context("No document is open")?;
        if !self.session.is_dirty() {
            return Ok(SaveOutcome::Unchanged);
        }
        document
            .save(&mut self.session)
            .with_context(|| format!("Save project {}", document.path().display()))?;
        self.status = "Project saved".into();
        self.error = None;
        if let Err(error) = self.discard_session_recovery() {
            self.error = Some(format!("Project saved. Retire recovery copy: {error:#}"));
        }
        Ok(SaveOutcome::Saved)
    }
}

const MAX_DRAFT_BYTES: u64 = 4 * 1024 * 1024;
const DRAFT_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    version: u32,
    source: String,
    manifest: serde_json::Value,
}

pub(super) trait DraftRecovery {
    fn draft_exists(&self) -> bool;
    fn write_draft(&self, session: &EditSession) -> Result<()>;
    fn restore_draft(&self, session: &mut EditSession) -> Result<()>;
}

fn draft_path(document: &Document) -> PathBuf {
    let mut name = document.path().as_os_str().to_os_string();
    name.push(".zeph-editor-draft");
    PathBuf::from(name)
}

impl DraftRecovery for Document {
    fn draft_exists(&self) -> bool {
        draft_path(self).is_file()
    }

    fn write_draft(&self, session: &EditSession) -> Result<()> {
        ensure!(
            !session.has_active_transaction() && session.is_dirty(),
            "a recovery draft requires committed unsaved edits"
        );
        self.check_source()
            .context("project manifest changed on disk; use Save As to keep the current edits")?;
        let manifest = serde_json::from_slice(&session.manifest_json()?)?;
        let bytes = serde_json::to_vec(&Draft {
            version: DRAFT_VERSION,
            source: self.source_fingerprint(),
            manifest,
        })?;
        ensure!(
            bytes.len() as u64 <= MAX_DRAFT_BYTES,
            "recovery draft exceeds 4 MiB"
        );
        let mut file = tempfile::NamedTempFile::new_in(self.root())?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        let path = draft_path(self);
        file.persist(&path)
            .map_err(|error| error.error)
            .with_context(|| format!("write recovery draft {}", path.display()))?;
        Ok(())
    }

    fn restore_draft(&self, session: &mut EditSession) -> Result<()> {
        self.check_source()
            .context("project manifest changed on disk; reopen it before restoring a draft")?;
        let path = draft_path(self);
        let file =
            fs::File::open(&path).with_context(|| format!("open draft {}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_DRAFT_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_DRAFT_BYTES,
            "recovery draft exceeds 4 MiB"
        );
        let draft: Draft = serde_json::from_slice(&bytes)?;
        ensure!(
            draft.version == DRAFT_VERSION,
            "unsupported recovery draft version"
        );
        ensure!(
            draft.source == self.source_fingerprint(),
            "draft belongs to an older version of this manifest"
        );
        let bytes = serde_json::to_vec(&draft.manifest)?;
        session.restore_manifest(self.root(), bytes.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{
        Editor,
        actions::{SAVE, SAVE_ALL},
        play,
    };
    use eframe::egui;
    use std::path::Path;
    use zeph_render::{EntityTransform, SceneDocuments, editing::EditCommand};

    #[test]
    fn save_as_native_descriptor_keeps_inline_source_and_becomes_folder_default() -> Result<()> {
        let root = tempfile::tempdir()?;
        let inline = root.path().join("project.json");
        let native = root.path().join(zeph_render::PROJECT_MANIFEST);
        fs::write(&inline, MANIFEST)?;
        let (mut document, mut session) = Document::load(root.path())?;
        assert_eq!(document.path(), inline);
        session.execute(EditCommand::SetProjectTitle {
            title: "Split copy".into(),
        })?;
        document.save_as(&mut session, &native)?;
        assert_eq!(document.path(), native);
        assert!(
            Document::load(&native)?
                .1
                .project()
                .scene_documents()
                .is_split()
        );
        assert_eq!(fs::read(&inline)?, MANIFEST);
        assert_eq!(Document::load(root.path())?.1.project().title, "Split copy");
        assert_eq!(Document::load(&inline)?.1.project().title, "Project");
        Ok(())
    }

    const MANIFEST: &[u8] = br#"{
        "version": 1,
        "title": "Project",
        "default_scene": "workshop",
        "scenes": [{
            "id": "workshop",
            "title": "Workshop",
            "background": [0, 0, 0],
            "geometry": {
                "type": "entities",
                "entities": [
                    {"id": "assembly", "name": "Assembly"},
                    {"id": "part", "name": "Part", "parent": "assembly"}
                ]
            }
        }]
    }"#;

    #[test]
    fn save_all_and_opt_in_save_before_play_respect_external_project_edits() -> Result<()> {
        for save_before_play in [false, true] {
            let root = tempfile::tempdir()?;
            let path = root.path().join("project.json");
            fs::write(&path, MANIFEST)?;
            fs::write(
                root.path().join(".zeph-editor-preferences.json"),
                serde_json::to_vec(&serde_json::json!({
                    "version": 1,
                    "save_before_play": save_before_play,
                }))?,
            )?;
            let (document, session) = Document::load(&path)?;
            let mut editor = Editor::from_session(session, root.path(), None);
            editor.document = Some(document);
            assert_eq!(editor.save_all_documents()?, SaveOutcome::Unchanged);
            editor.apply_edit(EditCommand::SetProjectTitle {
                title: "Local edit".into(),
            })?;
            editor.change_play(play::Command::Start)?;
            editor.change_play(play::Command::Stop)?;
            assert_eq!(editor.session.is_dirty(), !save_before_play);
            let on_disk = Document::load(&path)?.1;
            assert_eq!(
                on_disk.project().title,
                if save_before_play {
                    "Local edit"
                } else {
                    "Project"
                }
            );
            editor.invoke_action(SAVE_ALL, None)?;

            editor.apply_edit(EditCommand::SetProjectTitle {
                title: "Pending change".into(),
            })?;
            let external = fs::read(&path)?;
            let mut external: serde_json::Value = serde_json::from_slice(&external)?;
            external["title"] = "External change".into();
            let external = serde_json::to_vec(&external)?;
            fs::write(&path, &external)?;
            let result = editor.change_play(play::Command::Start);
            if save_before_play {
                let error = result.unwrap_err();
                assert!(format!("{error:#}").contains("changed on disk"));
                assert!(!editor.play.active());
            } else {
                result?;
                editor.change_play(play::Command::Stop)?;
            }
            assert_eq!(fs::read(&path)?, external);
            assert!(editor.session.is_dirty());
        }
        Ok(())
    }

    fn edited_document() -> Result<(tempfile::TempDir, Document, EditSession)> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("project.json"), MANIFEST)?;
        let (document, mut session) = Document::load(root.path())?;
        session.execute(EditCommand::SetEntityTransform {
            scene: "workshop".into(),
            entity: "part".into(),
            transform: EntityTransform {
                translation: [1.0, 2.0, 3.0],
                ..EntityTransform::default()
            },
        })?;
        Ok((root, document, session))
    }

    fn split_document() -> Result<(tempfile::TempDir, PathBuf)> {
        let root = tempfile::tempdir()?;
        let session = EditSession::read_manifest(MANIFEST)?;
        let prepared = session.prepare_manifest(root.path(), Some(&SceneDocuments::default()))?;
        let manifest = root.path().join("project.json");
        install_copy(&manifest, prepared.bytes())?;
        prepared.commit();
        Ok((root, manifest))
    }

    fn scene_file(index: &Path) -> Result<PathBuf> {
        let document: serde_json::Value = serde_json::from_slice(&fs::read(index)?)?;
        Ok(index
            .parent()
            .unwrap()
            .join(document["scene_files"][0]["path"].as_str().unwrap()))
    }

    fn press_save(editor: &mut Editor, project_settings: bool) {
        let context = egui::Context::default();
        let input = egui::RawInput {
            modifiers: egui::Modifiers::COMMAND,
            events: vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: Some(egui::Key::S),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let _ = context.run_ui(input, |ui| {
            if project_settings {
                editor.handle_project_settings_shortcut(ui.ctx());
            } else {
                editor.handle_shortcut(ui.ctx());
            }
        });
    }

    #[test]
    fn project_save_keeps_clean_shortcuts_quiet_and_saves_dirty_split_documents() -> Result<()> {
        let (root, path) = split_document()?;
        let (document, session) = Document::load(&path)?;
        let mut editor = Editor::from_session(session, root.path(), None);
        editor.document = Some(document);
        let original_index = fs::read(&path)?;
        let original_scene = scene_file(&path)?;
        let original_scene_bytes = fs::read(&original_scene)?;
        let original_status = editor.status.clone();

        press_save(&mut editor, false);
        press_save(&mut editor, true);
        editor.invoke_action(SAVE, None)?;
        assert!(editor.error.is_none());
        assert_eq!(editor.status, original_status);
        assert_eq!(fs::read(&path)?, original_index);
        assert_eq!(fs::read(&original_scene)?, original_scene_bytes);

        editor.session.execute(EditCommand::SetProjectTitle {
            title: "Saved index".into(),
        })?;
        press_save(&mut editor, false);
        assert!(editor.error.is_none());
        assert!(!editor.session.is_dirty());
        assert_eq!(editor.status, "Project saved");
        assert_eq!(scene_file(&path)?, original_scene);
        assert_eq!(fs::read(&original_scene)?, original_scene_bytes);
        assert_eq!(Document::load(&path)?.1.project().title, "Saved index");

        editor.session.execute(EditCommand::SetSceneTitle {
            scene: "workshop".into(),
            title: "Saved scene".into(),
        })?;
        press_save(&mut editor, true);
        assert!(editor.error.is_none());
        assert!(!editor.session.is_dirty());
        assert_ne!(scene_file(&path)?, original_scene);
        assert_eq!(
            Document::load(&path)?.1.project().scenes[0].title,
            "Saved scene"
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn project_save_reports_a_blocked_replace_and_can_retry() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, path) = split_document()?;
        let bytes = fs::read(&path)?;
        let (document, mut session) = Document::load(&path)?;
        session.execute(EditCommand::SetSceneTitle {
            scene: "workshop".into(),
            title: "Retry me".into(),
        })?;
        let mut editor = Editor::from_session(session, root.path(), None);
        editor.document = Some(document);

        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)?;
        press_save(&mut editor, false);
        let error = editor.error.as_deref().context("missing save error")?;
        assert!(error.contains("replace"), "{error}");
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(editor.session.is_dirty());
        assert_eq!(fs::read(&path)?, bytes);
        assert_eq!(fs::read_dir(root.path().join("scenes"))?.count(), 1);
        drop(lock);

        press_save(&mut editor, false);
        assert!(editor.error.is_none());
        assert!(!editor.session.is_dirty());
        assert_eq!(
            Document::load(&path)?.1.project().scenes[0].title,
            "Retry me"
        );
        Ok(())
    }

    #[test]
    fn split_scene_save_as_installs_an_independent_index_and_reuses_unchanged_files_on_save()
    -> Result<()> {
        let (root, original) = split_document()?;
        let original_file = scene_file(&original)?;
        let original_bytes = fs::read(&original_file)?;
        let (mut doc, mut session) = Document::load(&original)?;
        session.execute(EditCommand::SetSceneTitle {
            scene: "workshop".into(),
            title: "Changed".into(),
        })?;
        let alternate = root.path().join("alternate.json");
        doc.save_as(&mut session, &alternate)?;
        let alternate_file = scene_file(&alternate)?;
        assert_ne!(alternate_file, original_file);
        assert_eq!(fs::read(&original_file)?, original_bytes);
        assert_eq!(
            Document::load(&alternate)?.1.project().scenes[0].title,
            "Changed"
        );
        assert_eq!(
            Document::load(&original)?.1.project().scenes[0].title,
            "Workshop"
        );
        session.execute(EditCommand::SetProjectTitle {
            title: "New index title".into(),
        })?;
        doc.save(&mut session)?;
        assert_eq!(scene_file(&alternate)?, alternate_file);
        assert_eq!(
            Document::load(&alternate)?.1.project().title,
            "New index title"
        );
        Ok(())
    }

    #[test]
    fn split_scene_failed_publish_and_external_edits_preserve_the_old_project() -> Result<()> {
        let (root, original) = split_document()?;
        let old_index = fs::read(&original)?;
        let old_file = scene_file(&original)?;
        let (mut doc, mut session) = Document::load(&original)?;
        session.execute(EditCommand::SetSceneTitle {
            scene: "workshop".into(),
            title: "Draft".into(),
        })?;
        doc.write_draft(&session)?;
        let occupied = root.path().join("occupied.json");
        fs::write(&occupied, b"other project")?;
        assert!(doc.save_as(&mut session, &occupied).is_err());
        assert_eq!(fs::read(&occupied)?, b"other project");
        assert_eq!(fs::read(&original)?, old_index);
        assert_eq!(fs::read_dir(root.path().join("scenes"))?.count(), 1);
        assert_eq!(
            Document::load(&original)?.1.project().scenes[0].title,
            "Workshop"
        );
        assert!(session.is_dirty());

        let external = fs::read_to_string(&old_file)?.replace("Workshop", "External");
        fs::write(&old_file, &external)?;
        assert!(format!("{:#}", doc.save(&mut session).unwrap_err()).contains("changed on disk"));
        assert_eq!(fs::read_to_string(&old_file)?, external);
        let (reopened, mut clean) = Document::load(&original)?;
        assert_eq!(clean.project().scenes[0].title, "External");
        assert!(
            reopened
                .restore_draft(&mut clean)
                .unwrap_err()
                .to_string()
                .contains("older version")
        );
        let rescue = root.path().join("rescue.json");
        doc.save_as(&mut session, &rescue)?;
        assert_eq!(
            Document::load(&rescue)?.1.project().scenes[0].title,
            "Draft"
        );
        assert_eq!(fs::read(&original)?, old_index);
        Ok(())
    }

    #[test]
    fn save_reopens_with_hierarchy_and_updates_saved_revision() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        assert!(session.is_dirty());
        document.save(&mut session)?;
        assert!(!session.is_dirty());
        let (_, reopened) = Document::load(root.path())?;
        let hierarchy = reopened.project().scenes[0].entities().unwrap();
        let entity = &hierarchy.entities[1];
        assert_eq!(entity.id, "part");
        assert_eq!(entity.parent.as_deref(), Some("assembly"));
        assert_eq!(entity.transform.translation, [1.0, 2.0, 3.0]);

        session.execute(EditCommand::Undo {})?;
        assert!(session.is_dirty());
        session.execute(EditCommand::Redo {})?;
        assert!(!session.is_dirty());
        session.execute(EditCommand::SetProjectTitle {
            title: "Saved again".into(),
        })?;
        document.save(&mut session)?;
        assert!(!session.is_dirty());
        assert_eq!(
            EditSession::load(root.path())?.project().title,
            "Saved again"
        );
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn save_as_switches_the_active_manifest_and_preserves_the_original() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        let original = root.path().join("project.json");
        let alternate = root.path().join("alternate.json");
        document.save_as(&mut session, &alternate)?;
        assert_eq!(document.path(), alternate);
        assert!(!session.is_dirty());
        assert_eq!(fs::read(&original)?, MANIFEST);
        session.execute(EditCommand::SetProjectTitle {
            title: "Alternate".into(),
        })?;
        document.save(&mut session)?;
        assert_eq!(Document::load(&alternate)?.1.project().title, "Alternate");
        assert_eq!(Document::load(&original)?.1.project().title, "Project");
        assert!(document.save_as(&mut session, &original).is_err());
        assert_eq!(document.path(), alternate);
        assert_eq!(fs::read(&original)?, MANIFEST);
        Ok(())
    }

    #[test]
    fn recovery_restores_an_unsaved_revision_and_rejects_an_older_source() -> Result<()> {
        let (root, document, edited) = edited_document()?;
        document.write_draft(&edited)?;
        assert_eq!(fs::read(root.path().join("project.json"))?, MANIFEST);
        let (mut document, mut session) = Document::load(root.path())?;
        document.restore_draft(&mut session)?;
        assert!(session.is_dirty());
        assert_eq!(session.manifest_json()?, edited.manifest_json()?);
        document.save(&mut session)?;
        let saved = session.manifest_json()?;
        assert!(document.restore_draft(&mut session).is_err());
        assert_eq!(session.manifest_json()?, saved);
        assert!(!session.is_dirty());
        Ok(())
    }

    #[test]
    fn save_preserves_external_changes_and_refuses_deleted_manifest() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        let path = root.path().join("project.json");
        let mut external = MANIFEST.to_vec();
        external.push(b'\n');
        fs::write(&path, &external)?;
        let error = document.save(&mut session).unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert!(session.is_dirty());
        assert_eq!(session.saved_revision(), 0);
        assert_eq!(fs::read(&path)?, external);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);

        fs::remove_file(&path)?;
        let error = document.save(&mut session).unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert!(session.is_dirty());
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn save_rejects_an_active_transaction() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        session.begin_transaction()?;
        session.preview_transaction([EditCommand::SetProjectTitle {
            title: "Preview".into(),
        }])?;
        assert!(document.save(&mut session).is_err());
        assert!(session.has_active_transaction());
        assert!(session.is_dirty());
        assert_eq!(session.project().title, "Preview");
        assert_eq!(fs::read(root.path().join("project.json"))?, MANIFEST);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn save_preserves_the_manifest_symlink_and_refuses_a_retarget() -> Result<()> {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir()?;
        let manifest = root.path().join("project.json");
        let first = root.path().join("first.json");
        fs::write(&first, MANIFEST)?;
        symlink(&first, &manifest)?;
        let (mut document, mut session) = Document::load(root.path())?;
        session.execute(EditCommand::SetProjectTitle {
            title: "First edit".into(),
        })?;
        document.save(&mut session)?;
        assert_eq!(fs::read_link(&manifest)?, first);
        assert_eq!(
            EditSession::load(root.path())?.project().title,
            "First edit"
        );

        let second = root.path().join("second.json");
        fs::copy(&first, &second)?;
        fs::remove_file(&manifest)?;
        symlink(&second, &manifest)?;
        session.execute(EditCommand::SetProjectTitle {
            title: "Second edit".into(),
        })?;
        assert!(document.save(&mut session).is_err());
        assert!(session.is_dirty());
        assert_eq!(fs::read(&second)?, fs::read(&first)?);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn blocked_replacement_preserves_old_manifest_and_can_retry() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;

        let (root, mut document, mut session) = edited_document()?;
        let path = root.path().join("project.json");
        const FILE_SHARE_READ: u32 = 1;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        let error = document.save(&mut session).unwrap_err();
        assert!(error.to_string().starts_with("replace "));
        assert!(session.is_dirty());
        assert_eq!(session.saved_revision(), 0);
        assert_eq!(fs::read(&path)?, MANIFEST);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);

        drop(held);
        document.save(&mut session)?;
        assert!(!session.is_dirty());
        assert_ne!(fs::read(&path)?, MANIFEST);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }
}
