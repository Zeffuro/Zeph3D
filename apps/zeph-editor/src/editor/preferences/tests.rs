use super::*;
use serde_json::json;

#[test]
fn drag_feedback_and_preview_quality_are_separate_for_new_preferences() {
    let legacy = Document::parse(br#"{"version":1,"lightweight_preview":true}"#).unwrap();
    assert!(legacy.values.fast_indexed_drag());

    let current =
        Document::parse(br#"{"version":1,"lightweight_preview":true,"fast_indexed_drag":false}"#)
            .unwrap();
    assert!(current.values.lightweight_preview);
    assert!(!current.values.fast_indexed_drag());

    let current = Document::parse(br#"{"version":1,"fast_indexed_drag":true}"#).unwrap();
    assert!(!current.values.lightweight_preview);
    assert!(current.values.fast_indexed_drag());
}

fn changed() -> Values {
    Values {
        viewport_anti_aliasing: "msaa4x".to_owned(),
        viewport_resolution: ResolutionMode::Adaptive,
        construction_grid: false,
        enabled_extensions: BTreeMap::from([("example.extension".to_owned(), false)]),
        ..Values::default()
    }
}

#[test]
fn persists_preferences_and_preserves_extension_and_document_data() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE);
    let before = br#"{"version":1,"enabled_extensions":{"missing.extension":true},"future":{"mode":["a",3]}}"#;
    fs::write(&path, before).unwrap();
    let (mut prefs, error) = Preferences::load(root.path());
    assert!(error.is_none(), "{error:?}");
    assert_eq!(prefs.current().viewport_anti_aliasing, "off");
    assert_eq!(prefs.current().viewport_resolution, ResolutionMode::Fixed);
    assert!(prefs.current().construction_grid);
    assert!(!prefs.current().rust_incremental);
    assert!(!prefs.current().ask_mesh_textures);
    assert_eq!(
        prefs.current().script_diagnostic_delay_ms,
        DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS
    );
    assert_eq!(
        prefs.current().console_timestamps,
        ConsoleTimestamps::WallClock
    );
    prefs.apply(prefs.current().clone()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);

    let mut values = prefs.current().clone();
    values.viewport_anti_aliasing = "msaa4x".to_owned();
    values.viewport_resolution = ResolutionMode::Adaptive;
    values.construction_grid = false;
    values.console_timestamps = ConsoleTimestamps::Elapsed;
    values.script_diagnostic_delay_ms = 750;
    values.rust_incremental = true;
    values.ask_mesh_textures = true;
    values
        .enabled_extensions
        .insert("example.extension".to_owned(), false);
    prefs.apply(values.clone()).unwrap();
    let exported: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(exported["version"], 1);
    assert_eq!(exported["construction_grid"], false);
    assert_eq!(exported["console_timestamps"], "elapsed");
    assert_eq!(exported["script_diagnostic_delay_ms"], 750);
    assert_eq!(exported["rust_incremental"], true);
    assert_eq!(exported["ask_mesh_textures"], true);
    assert_eq!(exported["future"], json!({"mode": ["a", 3]}));
    let (restored, error) = Preferences::load(root.path());
    assert!(error.is_none(), "{error:?}");
    assert_eq!(restored.current(), &values);

    values.viewport_anti_aliasing = "off".to_owned();
    values.console_timestamps = ConsoleTimestamps::WallClock;
    values.script_diagnostic_delay_ms = DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS;
    values.rust_incremental = false;
    values.ask_mesh_textures = false;
    values.enabled_extensions.remove("example.extension");
    prefs.reset(values.clone()).unwrap();
    let exported: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(exported["future"], json!({"mode": ["a", 3]}));
    assert!(exported.get("console_timestamps").is_none());
    assert!(exported.get("script_diagnostic_delay_ms").is_none());
    assert!(exported.get("rust_incremental").is_none());
    assert!(exported.get("ask_mesh_textures").is_none());
    assert_eq!(
        exported["enabled_extensions"],
        json!({"missing.extension": true})
    );
    assert_eq!(prefs.current(), &values);
}

#[test]
fn export_presets_round_trip_with_other_workspace_preferences() {
    use crate::editor::exporter::{PresetEdit, Target};

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE);
    fs::write(
        &path,
        br#"{"version":1,"construction_grid":true,"future":"keep"}"#,
    )
    .unwrap();
    let (mut prefs, error) = Preferences::load(root.path());
    assert!(error.is_none());
    assert!(prefs.current().export_presets.is_empty());
    let mut values = prefs.current().clone();
    PresetEdit::Save {
        name: "  Studio QA  ".into(),
        preset: Preset {
            target: Target::Linux,
            output: " releases/studio qa ".into(),
            player: " tools/zeph-player ".into(),
            nvidia: zeph_streamline::ExportPolicy::IfAvailable,
            ..Preset::default()
        },
    }
    .apply(&mut values.export_presets)
    .unwrap();
    prefs.apply(values.clone()).unwrap();
    let restored = Preferences::load(root.path()).0;
    assert_eq!(restored.current(), &values);
    let serialized: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(serialized["future"], "keep");
    assert_eq!(
        serialized["export_presets"]["Studio QA"],
        json!({
            "target":"linux", "output":"releases/studio qa", "player":"tools/zeph-player",
            "nvidia":"if_available", "profile":"checked"
        })
    );
    PresetEdit::Remove("Studio QA".into())
        .apply(&mut values.export_presets)
        .unwrap();
    prefs.apply(values).unwrap();
    let serialized: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert!(serialized.get("export_presets").is_none());
    assert_eq!(serialized["future"], "keep");
}

#[test]
fn invalid_documents_remain_unchanged_until_explicit_reset() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE);
    for contents in [
        "{",
        "[]",
        "[1]",
        "{}",
        r#"{"version":0}"#,
        r#"{"version":2}"#,
        r#"{"version":1,"version":1}"#,
        r#"{"version":1,"viewport_anti_aliasing":"unknown"}"#,
        r#"{"version":1,"viewport_anti_aliasing":"off","viewport_anti_aliasing":"msaa4x"}"#,
        r#"{"version":1,"enabled_extensions":{"ext":false,"ext":true}}"#,
        r#"{"version":1,"future":1,"future":2}"#,
    ] {
        fs::write(&path, contents).unwrap();
        let (mut prefs, error) = Preferences::load(root.path());
        assert!(error.is_some(), "{contents}");
        assert_eq!(prefs.current(), &Values::default(), "{contents}");
        assert!(prefs.apply(changed()).is_err(), "{contents}");
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        prefs.reset(Values::default()).unwrap();
        let (reopened, error) = Preferences::load(root.path());
        assert!(error.is_none(), "{error:?}");
        assert_eq!(reopened.current(), &Values::default());
        prefs.apply(changed()).unwrap();
    }
}

#[test]
fn creates_on_first_change_and_keeps_state_after_write_failure() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("workspace");
    let path = root.join(FILE);
    let (mut prefs, error) = Preferences::load(&root);
    assert!(error.is_none());
    assert!(prefs.apply(changed()).is_err());
    assert_eq!(prefs.current(), &Values::default());
    assert!(!path.exists());

    fs::create_dir(&root).unwrap();
    prefs.apply(changed()).unwrap();
    let (reopened, error) = Preferences::load(&root);
    assert!(error.is_none(), "{error:?}");
    assert_eq!(reopened.current(), &changed());
}

#[test]
fn defers_to_external_changes_for_missing_valid_and_invalid_documents() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE);
    let (mut missing, error) = Preferences::load(root.path());
    assert!(error.is_none());
    missing.apply(Values::default()).unwrap();
    assert!(!path.exists());

    let original = r#"{"version":1,"external":true}"#;
    fs::write(&path, original).unwrap();
    assert!(missing.apply(changed()).is_err());
    assert_eq!(missing.current(), &Values::default());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    let (mut valid, error) = Preferences::load(root.path());
    assert!(error.is_none());
    fs::write(&path, "{").unwrap();
    assert!(valid.apply(changed()).is_err());
    assert_eq!(valid.current(), &Values::default());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");

    let (mut invalid, error) = Preferences::load(root.path());
    assert!(error.is_some());
    fs::write(&path, r#"{"version":2}"#).unwrap();
    assert!(invalid.reset(Values::default()).is_err());
    assert_eq!(invalid.current(), &Values::default());
    assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"version":2}"#);
}

#[test]
fn rejects_oversized_input_and_invalid_candidates_without_mutation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(FILE);
    let (mut prefs, error) = Preferences::load(root.path());
    assert!(error.is_none());
    let mut values = changed();
    values.viewport_anti_aliasing = "unknown".to_owned();
    assert!(prefs.apply(values).is_err());
    let mut values = changed();
    values
        .enabled_extensions
        .insert("x".repeat(MAX_FILE_BYTES), true);
    assert!(prefs.apply(values).is_err());
    assert_eq!(prefs.current(), &Values::default());
    assert!(!path.exists());

    let oversized = vec![b' '; MAX_FILE_BYTES + 1];
    fs::write(&path, &oversized).unwrap();
    let (mut prefs, error) = Preferences::load(root.path());
    assert!(error.is_some());
    assert!(prefs.reset(Values::default()).is_err());
    assert_eq!(fs::read(&path).unwrap(), oversized);
}
