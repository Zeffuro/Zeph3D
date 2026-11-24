use super::*;
use std::path::Path;

const RECENTS: &str = "inspect_recent_projects";

fn open(path: &Path, unsaved: &str) -> Value {
    json!({"kind":"open_recent_project", "path":path, "unsaved":unsaved})
}

fn rename(title: &str) -> Value {
    json!({"kind":"invoke","action":"set_project_title",
           "edit":{"command":"set_project_title","title":title}})
}

#[test]
fn recent_switch_preserves_failed_and_cancelled_edits_and_reopens_saved_projects() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let original = root.path().join("project.json");
    let alternate = root.path().join("alternate.json");
    let missing = root.path().join("removed.json");
    write_fixture(&original)?;
    write_fixture(&alternate)?;
    write_fixture(&missing)?;
    let original_bytes = fs::read(&original)?;
    request_all_with_state(&missing, Some(&state), &[])?;
    fs::remove_file(&missing)?;
    request_all_with_state(&alternate, Some(&state), &[])?;
    let saved_as = root.path().join("saved-as.json");
    let requests = [
        json!({"kind":RECENTS}),
        rename("Must survive"),
        open(&alternate, "reject"),
        open(&missing, "save"),
        json!({"kind":"inspect"}),
        json!({"kind":"remove_missing_recent_projects"}),
        open(&alternate, "save"),
        json!({"kind":"inspect"}),
        rename("Discard this title"),
        open(&original, "discard"),
        json!({"kind":"inspect"}),
        json!({"kind":"save_as","path":saved_as}),
        json!({"kind":RECENTS}),
    ];
    let replies = request_all_with_state(&original, Some(&state), &requests)?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            matches!(index, 2 | 3),
            "{reply}"
        );
    }
    let result = |i: usize| &replies[i]["result"];
    let paths = |i| {
        result(i)["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["path"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        paths(0),
        [json!(original), json!(alternate), json!(missing)]
    );
    assert_eq!(result(4)["project"]["title"], "Must survive");
    assert_eq!(result(4)["dirty"], true);
    assert_eq!(paths(5), [json!(original), json!(alternate)]);
    assert_eq!(result(7)["manifest"], json!(alternate));
    assert_eq!(result(7)["dirty"], false);
    assert_eq!(result(10)["project"]["title"], "Must survive");
    assert_eq!(result(10)["manifest"], json!(original));
    assert_eq!(result(10)["dirty"], false);
    assert_eq!(
        paths(12),
        [json!(saved_as), json!(original), json!(alternate)]
    );
    let saved: Value = serde_json::from_slice(&fs::read(original)?)?;
    assert_eq!(saved["title"], "Must survive");
    assert_eq!(fs::read(alternate)?, original_bytes);

    let reopened = request_all_with_state(&saved_as, Some(&state), &[json!({"kind":RECENTS})])?;
    assert_eq!(reopened[0]["result"], *result(12));
    let isolated = request_all(&saved_as, &[json!({"kind":RECENTS})])?;
    assert_eq!(
        isolated[0]["result"]["projects"].as_array().unwrap().len(),
        1
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn save_and_open_alias_reads_fresh_manifest_in_the_new_project_root() -> Result<()> {
    let root = tempfile::tempdir()?;
    let original = root.path().join("project.json");
    write_fixture(&original)?;
    let other = root.path().join("other");
    fs::create_dir(&other)?;
    let alias = other.join("project.json");
    std::os::unix::fs::symlink(&original, &alias)?;
    let replies = request_all(
        &original,
        &[
            json!({"kind":"open_document", "path":alias}),
            json!({"kind":"open_document", "path":original}),
            rename("Alias sees this save"),
            open(&alias, "save"),
            json!({"kind":"inspect"}),
            json!({"kind":RECENTS}),
        ],
    )?;
    assert!(
        replies.iter().all(|reply| reply.get("error").is_none()),
        "{replies:?}"
    );
    let state = &replies[4]["result"];
    assert_eq!(state["manifest"], json!(alias));
    assert_eq!(state["project"]["title"], "Alias sees this save");
    assert_eq!(state["dirty"], false);
    assert_eq!(
        replies[5]["result"]["projects"].as_array().unwrap().len(),
        2
    );
    Ok(())
}
