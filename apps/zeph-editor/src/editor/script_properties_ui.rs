use std::path::{Path, PathBuf};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    components::{ComponentRecord, ComponentValue},
    script_properties::{
        ScriptAssetKind, ScriptProperties, ScriptProperty, ScriptPropertyKind, ScriptValue,
        override_key,
    },
};

use super::assets::{AssetBrowser, BrowserKind};
use super::workbench_inspector::{
    PropertyAction, PropertyRowOptions, PropertyRowOrigin, property_checkbox, property_row_with,
};

mod controls;
mod unused;
use controls::{Drafts, FieldValue};

pub(super) enum Reference<'a> {
    Entity(Option<&'a str>),
    Asset(ScriptAssetKind, Option<&'a AssetId>),
    Prefab(Option<&'a str>),
}

#[derive(Clone, Copy)]
pub(super) struct Records<'a> {
    pub active: &'a ComponentRecord,
    pub selected: &'a [&'a ComponentRecord],
}

#[derive(Default)]
pub(super) struct Inspector {
    schema: Option<CachedSchema>,
    drafts: Drafts,
}

struct CachedSchema {
    root: PathBuf,
    source: AssetId,
    revision: (u64, u64),
    properties: Result<ScriptProperties, String>,
    language: &'static str,
}

impl Inspector {
    pub(super) fn refresh(&mut self, root: &Path, source: &AssetId, assets: &AssetBrowser) {
        let revision = assets.script_revision();
        if self.schema.as_ref().is_some_and(|schema| {
            schema.root == root && schema.source == *source && schema.revision == revision
        }) {
            return;
        }
        let rust = source.as_str().starts_with("plugin/");
        let properties = if rust {
            rust_properties(root, source)
        } else {
            assets
                .read_script(source)
                .and_then(|(_, text)| ScriptProperties::parse(&text))
        }
        .map_err(|error| format!("{source} — {error:#}"));
        if self.schema.as_ref().is_none_or(|schema| {
            schema.root != root || schema.source != *source || schema.properties != properties
        }) {
            self.clear_draft();
        }
        self.schema = Some(CachedSchema {
            root: root.to_owned(),
            source: source.clone(),
            revision,
            properties,
            language: if rust { "Rust Script" } else { "Luau Script" },
        });
    }

    pub(super) fn clear(&mut self) {
        self.schema = None;
        self.drafts = Drafts::default();
    }

    pub(super) fn clear_draft(&mut self) {
        self.drafts = Drafts::default();
    }

    pub(super) fn matches(
        &self,
        record: &ComponentRecord,
        single: bool,
        matches: impl Fn(&[&str]) -> bool,
    ) -> bool {
        self.schema
            .as_ref()
            .is_some_and(|schema| match &schema.properties {
                Ok(properties) => properties
                    .fields()
                    .iter()
                    .any(|field| matches(&field_labels(schema, field))),
                Err(_) => matches(&["Script Properties", schema.language]),
            })
            || (single && self.matches_unused(record, matches))
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        records: Records<'_>,
        editable: bool,
        origin: Option<PropertyRowOrigin>,
        matches: impl Fn(&[&str]) -> bool,
        mut choose_reference: impl FnMut(
            &mut egui::Ui,
            Reference<'_>,
            egui::Id,
            bool,
        ) -> Option<ScriptValue>,
    ) -> Option<(String, Option<ComponentValue>)> {
        ui.add_enabled_ui(editable, |ui| {
            let mut edit = None;
            if let Some(schema) = &self.schema {
                match &schema.properties {
                    Ok(properties) => {
                        for field in properties
                            .fields()
                            .iter()
                            .filter(|field| matches(&field_labels(schema, field)))
                        {
                            let next = ui
                                .push_id((schema.source.as_str(), &field.name), |ui| {
                                    property(
                                        ui,
                                        field,
                                        &schema.source,
                                        records,
                                        &mut self.drafts,
                                        &mut choose_reference,
                                        origin,
                                    )
                                })
                                .inner;
                            edit = next.or(edit);
                        }
                    }
                    Err(error) if matches(&["Script Properties", schema.language]) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    Err(_) => {}
                }
            }
            if records.selected.len() != 1 {
                return edit;
            }
            self.show_unused(ui, records.active, matches)
                .map(|key| (key, None))
                .or(edit)
        })
        .inner
    }
}

fn field_labels<'a>(schema: &CachedSchema, field: &'a ScriptProperty) -> [&'a str; 6] {
    [
        "Script Properties",
        schema.language,
        &field.label,
        &field.name,
        match field.kind {
            ScriptPropertyKind::Entity => "Entity reference",
            ScriptPropertyKind::Asset => "Asset reference",
            ScriptPropertyKind::Prefab => "Prefab reference",
            _ => "",
        },
        field
            .asset_kind
            .map_or("", |kind| BrowserKind::from(kind).label()),
    ]
}

#[cfg(feature = "wasm")]
fn rust_properties(root: &Path, id: &AssetId) -> anyhow::Result<ScriptProperties> {
    zeph_render::rust_script_properties(&zeph_asset::load_wasm_plugin(root, id)?)
}

#[cfg(not(feature = "wasm"))]
fn rust_properties(_: &Path, _: &AssetId) -> anyhow::Result<ScriptProperties> {
    Ok(ScriptProperties::default())
}

fn property(
    ui: &mut egui::Ui,
    field: &ScriptProperty,
    source: &AssetId,
    records: Records<'_>,
    drafts: &mut Drafts,
    choose_reference: &mut impl FnMut(
        &mut egui::Ui,
        Reference<'_>,
        egui::Id,
        bool,
    ) -> Option<ScriptValue>,
    origin: Option<PropertyRowOrigin>,
) -> Option<(String, Option<ComponentValue>)> {
    let key = override_key(source, &field.name);
    let current = field.value(source, records.active);
    let mixed = records.selected.len() > 1
        && records
            .selected
            .iter()
            .any(|record| field.value(source, record) != current);
    let authored = records
        .selected
        .iter()
        .any(|record| record.fields().contains_key(&key));
    let stale = records.selected.iter().any(|record| {
        record
            .fields()
            .get(&key)
            .is_some_and(|raw| field.decode_override(raw).is_none())
    });
    let id = ui.make_persistent_id("script-property");
    let reset_help = if authored && origin.is_some() {
        format!(
            "Set {} to its script default in this component",
            field.label
        )
    } else if authored {
        format!("Reset {} to its script default", field.label)
    } else {
        "Using the script default".into()
    };
    let (value, reset) = property_row_with(
        ui,
        &field.label,
        PropertyRowOptions {
            help: Some(field.description.as_deref().unwrap_or(&field.name)),
            origin,
            toggle_label: matches!(current, ComponentValue::Bool(_)),
            action: Some(PropertyAction {
                label: "Reset",
                enabled: authored,
                help: &reset_help,
            }),
            ..Default::default()
        },
        |ui, label| match current {
            ComponentValue::Bool(mut value) => {
                property_checkbox(ui, &label, &field.label, &mut value, mixed, true)
                    .changed()
                    .then_some(ComponentValue::Bool(value))
            }
            ComponentValue::Script(ScriptValue::Entity(value)) => {
                choose_reference(ui, Reference::Entity(value.as_deref()), label.id, mixed)
                    .map(ComponentValue::Script)
            }
            ComponentValue::Script(ScriptValue::Asset(value)) => choose_reference(
                ui,
                Reference::Asset(field.asset_kind?, value.as_ref()),
                label.id,
                mixed,
            )
            .map(ComponentValue::Script),
            ComponentValue::Script(ScriptValue::Prefab(value)) => {
                choose_reference(ui, Reference::Prefab(value.as_deref()), label.id, mixed)
                    .map(ComponentValue::Script)
            }
            current => drafts.show(
                ui,
                field,
                FieldValue {
                    current,
                    mixed,
                    stale,
                },
                id,
                label.id,
            ),
        },
    );
    if mixed {
        ui.label("Mixed values");
    }
    if reset {
        drafts.reset(id);
    }
    if let Some(error) = drafts.error(id) {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if stale {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "Saved override is invalid. The script default is in use.",
        );
    }
    if reset {
        Some((key, None))
    } else {
        value.map(|value| (key, Some(value)))
    }
}

fn typed_value(field: &ScriptProperty, text: &str) -> Result<ComponentValue, String> {
    let number = text
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "Enter a finite number".to_owned())?;
    let value = ComponentValue::Number(number);
    if field.accepts(&value) {
        return Ok(value);
    }
    let error = match field.range {
        Some([min, _]) if number < min => format!("Enter {min} or greater"),
        Some([_, max]) => format!("Enter {max} or less"),
        None => "Enter a valid number".to_owned(),
    };
    Err(error)
}

#[cfg(test)]
mod tests {
    mod asset_reference;
    mod prefab_reference;
    mod unused;

    use std::fs;

    use zeph_render::{
        components::LUAU_SCRIPT_ID,
        editing::{EditCommand, EntityPropertyEdit},
    };

    use crate::editor::{Document, Editor, scene_entities};

    use super::*;

    const MANIFEST: &str = r#"{
        "version":1,"title":"Project","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"},
                "components":[{"type":"zeph/luau-script","version":1,"fields":{"source":"script/motion"}}]},
                {"id":"beacon","name":"Beacon","visual":{"type":"cube"}}]
        }}]}"#;
    const SCRIPT: &str = r#"--@property {"name":"steering","label":"Enable steering","default":false}
return function() return {} end
"#;

    #[test]
    fn untouched_inspector_script_slider_keeps_the_declared_value() -> anyhow::Result<()> {
        use egui::accesskit::Role;

        const LABEL: &str = "Maximale Geschwindigkeit der Spielfigur bei seitlicher Bewegung";
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(root.join("project.json"), MANIFEST)?;
        fs::create_dir_all(root.join("assets/script"))?;
        fs::write(
            root.join("assets/script/motion.luau"),
            format!(
                "--@property {{\"name\":\"speed\",\"label\":\"{LABEL}\",\"type\":\"number_slider\",\"default\":1.2345679,\"min\":0,\"max\":100}}\nreturn function() return {{}} end\n"
            ),
        )?;
        let tab = || {
            [true, false]
                .map(|pressed| egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .to_vec()
        };
        for width in [175.0, 380.0] {
            let (document, session) = Document::load(root)?;
            let mut editor = Editor::from_session(session, root, None);
            editor.document = Some(document);
            let context = egui::Context::default();
            context.enable_accesskit();
            let original = editor.session.manifest_json()?;
            let draw = |editor: &mut Editor, events| draw_at_width(&context, editor, events, width);
            let tree = draw(&mut editor, vec![])
                .platform_output
                .accesskit_update
                .unwrap();
            let (label, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Label && node.value() == Some(LABEL))
                .expect("expanded property label");
            let control = |role| {
                let (id, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == role && node.labelled_by().contains(label))
                    .expect("named slider control");
                assert_eq!(node.numeric_value(), Some(f64::from(1.234_567_9_f32)));
                assert!(node.bounds().unwrap().x1 <= f64::from(width));
                *id
            };
            let rail = control(Role::Slider);
            let target = control(Role::SpinButton);
            assert_ne!(rail, target);
            let focused = || context.memory(|memory| memory.focused().map(|id| id.accesskit_id()));
            for _ in 0..50 {
                if focused() == Some(target) {
                    break;
                }
                draw(&mut editor, tab());
            }
            assert_eq!(focused(), Some(target));
            draw(&mut editor, vec![]);
            draw(&mut editor, tab());
            assert_ne!(focused(), Some(target));
            assert_eq!(editor.session.manifest_json()?, original);
            assert!(!editor.session.is_dirty());
            assert!(!editor.session.can_undo());
        }
        Ok(())
    }

    #[test]
    fn script_property_controls_edit_reset_and_reload_saved_source() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(root.join("project.json"), MANIFEST)?;
        fs::create_dir_all(root.join("assets/script"))?;
        fs::write(root.join("assets/script/motion.luau"), SCRIPT)?;
        let (document, session) = Document::load(root)?;
        let mut editor = Editor::from_session(session, root, None);
        editor.document = Some(document);
        let context = egui::Context::default();
        let source = AssetId::parse("script/motion")?;
        let key = override_key(&source, "steering");

        let output = draw(&context, &mut editor, Vec::new());
        assert!(position(&output, "Luau Script").is_some());
        assert!(position(&output, "Enable steering").is_some());
        assert!(position(&output, "Script Properties").is_none());
        let add = position(&output, "Add Component").expect("Inspector component toolbar");
        let remove = position(&output, "Remove Component").expect("Inspector removal action");
        assert!(remove.x > add.x && (remove.y - add.y).abs() <= 2.0);
        assert!(position(&output, "Open Script").is_none());
        click(&context, &mut editor, "Luau Script");
        for _ in 0..20 {
            draw(&context, &mut editor, Vec::new());
        }
        let collapsed = draw(&context, &mut editor, vec![]);
        assert!(position(&collapsed, "Enable steering").is_none());
        assert_eq!(position(&collapsed, "Remove Component"), Some(remove));
        click(&context, &mut editor, "Search properties");
        let search = draw(
            &context,
            &mut editor,
            vec![egui::Event::Text("LuAu steering".to_owned())],
        );
        assert!(position(&search, "Enable steering").is_some());
        assert!(position(&search, "Speed").is_none());
        assert_eq!(authored(&editor, &key), None);
        click(&context, &mut editor, "Enable steering");
        assert_eq!(authored(&editor, &key), Some(serde_json::Value::Bool(true)));
        click(&context, &mut editor, "Reset");
        assert_eq!(authored(&editor, &key), None);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(authored(&editor, &key), Some(serde_json::Value::Bool(true)));

        let updated = SCRIPT.replace("Enable steering", "Steering assistance");
        let (path, saved) = editor.assets.read_script(&source)?;
        editor
            .assets
            .save_script(&source, &path, &saved, &updated)?;
        let output = draw(&context, &mut editor, Vec::new());
        assert!(position(&output, "Steering assistance").is_some());
        assert_eq!(authored(&editor, &key), Some(serde_json::Value::Bool(true)));
        Ok(())
    }

    #[test]
    fn declared_script_properties_present_mixed_values_and_apply_one_undo() -> anyhow::Result<()> {
        use serde_json::json;

        let project = tempfile::tempdir()?;
        let root = project.path();
        let source = AssetId::parse("script/motion")?;
        let steering = override_key(&source, "steering");
        let target = override_key(&source, "target");
        let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST)?;
        let entities = manifest["scenes"][0]["geometry"]["entities"]
            .as_array_mut()
            .unwrap();
        entities.push(json!({
            "id":"peer", "name":"Peer",
            "components":[{"type":LUAU_SCRIPT_ID,"version":1,"fields":{
                "source":"script/motion", (steering.as_str()):true,
                (target.as_str()):{"type":"entity","value":"beacon"}
            }}]
        }));
        entities.push(json!({
            "id":"other", "name":"Other",
            "components":[{"type":LUAU_SCRIPT_ID,"version":1,"fields":{"source":"script/other"}}]
        }));
        fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
        fs::create_dir_all(root.join("assets/script"))?;
        let script = format!(
            "--@property {{\"name\":\"target\",\"type\":\"entity\",\"default\":null}}\n{SCRIPT}"
        );
        fs::write(root.join("assets/script/motion.luau"), &script)?;
        fs::write(root.join("assets/script/other.luau"), script)?;
        let (document, session) = Document::load(root)?;
        let mut editor = Editor::from_session(session, root, None);
        editor.document = Some(document);
        let context = egui::Context::default();
        context.enable_accesskit();
        draw(&context, &mut editor, Vec::new());
        let scene = scene_entities(&editor.session, "lab").unwrap().clone();
        let original = editor.session.manifest_json()?;
        let revision = editor.session.revision();

        for (secondary, reason) in [
            (
                "beacon",
                "Attach the script to every selected entity to edit its properties.",
            ),
            (
                "other",
                "Select entities that use the same script source to edit its properties.",
            ),
        ] {
            assert!(
                editor
                    .entities
                    .select_entity("lab", &scene, Some(secondary), false)
            );
            assert!(
                editor
                    .entities
                    .select_entity("lab", &scene, Some("actor"), true)
            );
            let frame = draw(&context, &mut editor, Vec::new());
            assert!(position(&frame, reason).is_some());
            assert!(position(&frame, "Enable steering").is_none());
        }

        assert!(
            editor
                .entities
                .select_entity("lab", &scene, Some("peer"), false)
        );
        assert!(
            editor
                .entities
                .select_entity("lab", &scene, Some("actor"), true)
        );
        let frame = draw(&context, &mut editor, Vec::new());
        assert!(position(&frame, "Enable steering").is_some());
        assert!(position(&frame, "Mixed values").is_some());
        let tree = frame.platform_output.accesskit_update.unwrap();
        assert!(tree.nodes.iter().any(|(_, node)| {
            node.role() == egui::accesskit::Role::CheckBox
                && node.label() == Some("Enable steering")
                && node.toggled() == Some(egui::accesskit::Toggled::Mixed)
        }));
        assert_eq!(editor.session.revision(), revision);
        assert_eq!(editor.session.manifest_json()?, original);

        click(&context, &mut editor, "Enable steering");
        assert_eq!(authored(&editor, &steering), Some(json!(true)));
        assert_eq!(editor.session.undo_history().len(), 1);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, original);

        click(&context, &mut editor, "Mixed");
        click(&context, &mut editor, "Unset");
        let unset = serde_json::to_value(ScriptValue::Entity(None))?;
        let scene = scene_entities(&editor.session, "lab").unwrap();
        for entity in scene
            .entities
            .iter()
            .filter(|entity| matches!(entity.id.as_str(), "actor" | "peer"))
        {
            assert_eq!(
                entity
                    .components
                    .get(LUAU_SCRIPT_ID)
                    .unwrap()
                    .fields()
                    .get(&target),
                Some(&unset)
            );
        }
        assert_eq!(editor.session.undo_history().len(), 1);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, original);
        Ok(())
    }

    #[test]
    fn script_entity_reference_picker_unsets_resets_and_clears_removed_properties()
    -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        fs::write(root.join("project.json"), MANIFEST)?;
        fs::create_dir_all(root.join("assets/script"))?;
        fs::write(
            root.join("assets/script/motion.luau"),
            concat!(
                "--@property {\"name\":\"target\",\"type\":\"entity\",\"default\":null}\n",
                "return function() return {} end\n",
            ),
        )?;
        let (document, session) = Document::load(root)?;
        let mut editor = Editor::from_session(session, root, None);
        editor.document = Some(document);
        let context = egui::Context::default();
        let source = AssetId::parse("script/motion")?;
        let key = override_key(&source, "target");
        let selected = serde_json::to_value(ScriptValue::Entity(Some("beacon".to_owned())))?;
        let unset = serde_json::to_value(ScriptValue::Entity(None))?;

        click(&context, &mut editor, "Search properties");
        draw(
            &context,
            &mut editor,
            vec![egui::Event::Text("target".into())],
        );
        click(&context, &mut editor, "Unset");
        click(&context, &mut editor, "Search scene entities");
        let output = draw(
            &context,
            &mut editor,
            vec![egui::Event::Text("beacon".into())],
        );
        assert!(position(&output, "Actor (actor)").is_none());
        click(&context, &mut editor, "Beacon (beacon)");
        assert_eq!(authored(&editor, &key), Some(selected.clone()));

        click(&context, &mut editor, "Beacon (beacon)");
        click(&context, &mut editor, "Unset");
        assert_eq!(authored(&editor, &key), Some(unset));
        click(&context, &mut editor, "Reset");
        assert_eq!(authored(&editor, &key), None);
        editor.apply_edit(EditCommand::Undo {})?;
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(authored(&editor, &key), Some(selected.clone()));

        let (path, saved) = editor.assets.read_script(&source)?;
        editor
            .assets
            .save_script(&source, &path, &saved, "return function() return {} end\n")?;
        let output = draw(&context, &mut editor, Vec::new());
        assert!(position(&output, "Unused entity references").is_some());
        click(&context, &mut editor, "Clear");
        assert_eq!(authored(&editor, &key), None);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(authored(&editor, &key), Some(selected.clone()));

        editor.apply_edit(EditCommand::SetEntityProperty {
            scene: "lab".into(),
            entities: vec!["actor".into()],
            property: EntityPropertyEdit::Component {
                component: LUAU_SCRIPT_ID.into(),
                property: "source".into(),
                value: None,
            },
        })?;
        click(&context, &mut editor, "Clear");
        assert_eq!(authored(&editor, &key), None);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(authored(&editor, &key), Some(selected));
        Ok(())
    }

    #[test]
    fn numeric_script_input_checks_bounds_and_finiteness() -> anyhow::Result<()> {
        let schema =
            ScriptProperties::parse(r#"--@property {"name":"gain","default":1,"min":0,"max":2}"#)?;
        let field = &schema.fields()[0];
        assert_eq!(typed_value(field, " 1.5 "), Ok(ComponentValue::Number(1.5)));
        assert_eq!(typed_value(field, "2"), Ok(ComponentValue::Number(2.0)));
        assert_eq!(typed_value(field, "-1"), Err("Enter 0 or greater".into()));
        assert_eq!(typed_value(field, "3"), Err("Enter 2 or less".into()));
        assert_eq!(
            typed_value(field, "NaN"),
            Err("Enter a finite number".into())
        );
        Ok(())
    }

    fn authored(editor: &Editor, key: &str) -> Option<serde_json::Value> {
        let scene = scene_entities(&editor.session, &editor.selected).unwrap();
        let record = editor
            .entities
            .selected_entity(scene)?
            .components
            .get(LUAU_SCRIPT_ID)?;
        record.fields().get(key).cloned()
    }

    fn draw(
        context: &egui::Context,
        editor: &mut Editor,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        draw_at_width(context, editor, events, 380.0)
    }

    fn draw_at_width(
        context: &egui::Context,
        editor: &mut Editor,
        events: Vec<egui::Event>,
        width: f32,
    ) -> egui::FullOutput {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 850.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.inspector_header(ui);
                editor.inspector(ui);
            },
        )
    }

    fn click(context: &egui::Context, editor: &mut Editor, label: &str) {
        let pos = position(&draw(context, editor, Vec::new()), label).expect(label);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            context,
            editor,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        );
    }

    fn position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, label))
    }
}
