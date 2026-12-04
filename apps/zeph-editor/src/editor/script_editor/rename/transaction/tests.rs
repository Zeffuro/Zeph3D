use std::{
    fs,
    time::{Duration, Instant},
};

use super::*;
use crate::editor::script_editor::{
    language::{RenamePosition, RenameRange, RenameTextEdit},
    tests::project,
};
use zeph_asset::AssetId;

const FIRST: &str = "local speed = 3\nreturn speed\n";
const SECOND: &str = "return speed\n";
const DRAFT: &str = "-- Keep unsaved work\n";

fn edits(path: &Path, positions: &[(u32, u32)]) -> RenameFileEdits {
    RenameFileEdits {
        uri: Url::from_file_path(path).unwrap(),
        edits: positions
            .iter()
            .map(|&(line, character)| RenameTextEdit {
                range: RenameRange {
                    start: RenamePosition { line, character },
                    end: RenamePosition {
                        line,
                        character: character + 5,
                    },
                },
                new_text: "step_rate".into(),
            })
            .collect(),
    }
}

#[test]
fn semantic_rename_applies_atomically_and_restores_unsaved_buffers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let scripts = temp.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(scripts.join("first.luau"), FIRST)?;
    fs::write(scripts.join("second.luau"), SECOND)?;
    let mut app = project(temp.path())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.editor.assets.scripts().len() != 2 {
        app.editor.assets.poll();
        if !app.editor.assets.is_busy() && app.editor.assets.scripts().len() != 2 {
            let _ = app.editor.assets.refresh();
        }
        ensure!(
            Instant::now() < deadline,
            "The test scripts never entered the asset catalog"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let assets = &app.editor.assets;
    let root = assets.source_project_root().canonicalize()?;
    let first = AssetId::parse("script/first")?;
    let second = AssetId::parse("script/second")?;
    let mut dock = ScriptEditor::default();
    dock.open(assets, first.clone())?;
    dock.documents[0].text.push_str(DRAFT);
    let inputs = Snapshot::capture(&dock, assets, &root, first.clone().into())?;
    assert_eq!(inputs.peers.len(), 1);
    assert_eq!(inputs.peers[0].1, SECOND);
    let snapshot = inputs.snapshot;
    let before_revision = dock.documents[0].revision;
    let saved_first = ScriptDocument::read(assets, &first, None)?.0;
    let saved_second = ScriptDocument::read(assets, &second, None)?.0;
    let mut batch = snapshot.preview(
        &dock,
        assets,
        vec![
            edits(&saved_first, &[(0, 6), (1, 7)]),
            edits(&saved_second, &[(0, 7)]),
        ],
    )?;
    assert_eq!(dock.documents.len(), 1);
    assert_eq!(dock.documents[0].text, format!("{FIRST}{DRAFT}"));

    fs::write(&saved_second, "return step_rate + 1\n")?;
    assert!(snapshot.validate(&dock, assets).is_err());
    assert!(batch.apply(&mut dock, assets, true).is_err());
    assert_eq!(dock.documents.len(), 1);
    assert_eq!(dock.documents[0].text, format!("{FIRST}{DRAFT}"));
    fs::write(&saved_second, SECOND)?;

    batch.apply(&mut dock, assets, true)?;
    let after_revision = dock.documents[0].revision;
    assert_ne!(before_revision, after_revision);
    assert_eq!(dock.documents.len(), 2);
    assert_eq!(
        dock.documents[0].text,
        format!("local step_rate = 3\nreturn step_rate\n{DRAFT}")
    );
    assert_eq!(dock.documents[1].text, "return step_rate\n");
    assert_eq!(fs::read_to_string(&saved_first)?, FIRST);
    assert_eq!(fs::read_to_string(&saved_second)?, SECOND);

    dock.documents[1]
        .text
        .push_str("-- changed after the rename\n");
    assert!(batch.apply(&mut dock, assets, false).is_err());
    assert!(dock.documents[0].text.contains("local step_rate"));
    dock.documents[1].text = "return step_rate\n".into();
    batch.apply(&mut dock, assets, false)?;
    assert_eq!(dock.documents[0].revision, before_revision);
    assert_eq!(dock.documents[0].text, format!("{FIRST}{DRAFT}"));
    assert_eq!(dock.documents[1].text, SECOND);
    batch.apply(&mut dock, assets, true)?;
    assert_eq!(dock.documents[0].revision, after_revision);
    dock.save_all(&mut app.editor.assets, &mut app.editor.session)?;
    assert!(fs::read_to_string(saved_first)?.contains("return step_rate"));
    assert_eq!(fs::read_to_string(saved_second)?, "return step_rate\n");
    Ok(())
}

#[test]
fn semantic_rename_rejects_files_outside_the_managed_scope() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let scripts = temp.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(scripts.join("first.luau"), FIRST)?;
    let app = project(temp.path())?;
    let assets = &app.editor.assets;
    let root = assets.source_project_root();
    let other = root.join("unmanaged.luau");
    fs::write(&other, SECOND)?;
    let first = AssetId::parse("script/first")?;
    let mut dock = ScriptEditor::default();
    dock.open(assets, first.clone())?;
    let snapshot = Snapshot::capture(&dock, assets, root, first.clone().into())?.snapshot;
    let managed = ScriptDocument::read(assets, &first, None)?.0;
    let response = snapshot.preview(
        &dock,
        assets,
        vec![edits(&managed, &[(0, 6)]), edits(&other, &[(0, 7)])],
    );
    assert!(
        response
            .err()
            .unwrap()
            .to_string()
            .contains("outside the editable sources")
    );
    assert_eq!(dock.documents[0].text, FIRST);
    assert_eq!(fs::read_to_string(other)?, SECOND);
    Ok(())
}
