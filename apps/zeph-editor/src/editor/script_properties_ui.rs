use std::path::{Path, PathBuf};

use eframe::egui;
use serde::Deserialize;
use zeph_asset::AssetId;
use zeph_render::{
    components::{ComponentRecord, ComponentValue},
    script_properties::{
        ScriptAssetKind, ScriptProperties, ScriptProperty, ScriptPropertyKind, ScriptValue,
        override_key, split_override_key,
    },
};

use super::assets::{AssetBrowser, BrowserKind};

mod controls;
use controls::Drafts;

pub(super) enum Reference<'a> {
    Entity(Option<&'a str>),
    Asset(ScriptAssetKind, Option<&'a AssetId>),
    Prefab(Option<&'a str>),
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

struct UnusedReference<'a> {
    key: &'a str,
    source: &'a str,
    name: &'a str,
    target: Option<String>,
    kind: ScriptPropertyKind,
}

impl UnusedReference<'_> {
    fn heading(&self) -> &'static str {
        match self.kind {
            ScriptPropertyKind::Asset => "Unused asset references",
            ScriptPropertyKind::Prefab => "Unused prefab references",
            _ => "Unused entity references",
        }
    }

    fn labels(&self) -> [&str; 4] {
        [
            self.heading(),
            self.source,
            self.name,
            self.target.as_deref().unwrap_or("Unset"),
        ]
    }

    fn show(&self, ui: &mut egui::Ui) -> bool {
        let [_, source, name, target] = self.labels();
        let details = format!("{name} ({source}, {target})");
        ui.horizontal(|ui| {
            let clear = ui
                .small_button("Clear")
                .on_hover_text(format!("Clear saved reference {name} from {source}"))
                .clicked();
            ui.add(egui::Label::new(&details).truncate())
                .on_hover_text(details);
            clear
        })
        .inner
    }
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
            || self
                .unused_references(record)
                .any(|reference| matches(&reference.labels()))
    }

    fn unused_references<'a>(
        &'a self,
        record: &'a ComponentRecord,
    ) -> impl Iterator<Item = UnusedReference<'a>> {
        record.fields().iter().filter_map(move |(key, value)| {
            let (source, name) = split_override_key(key)?;
            let (kind, target, asset_kind) = match ScriptValue::deserialize(value).ok()? {
                ScriptValue::Entity(target) => (ScriptPropertyKind::Entity, target, None),
                ScriptValue::Asset(target) => {
                    let asset_kind = target.as_ref().and_then(ScriptAssetKind::of);
                    (
                        ScriptPropertyKind::Asset,
                        target.map(String::from),
                        asset_kind,
                    )
                }
                ScriptValue::Prefab(target) => (ScriptPropertyKind::Prefab, target, None),
                _ => return None,
            };
            let active = self.schema.as_ref().is_some_and(|schema| {
                schema.source.as_str() == source
                    && schema.properties.as_ref().is_ok_and(|properties| {
                        properties.fields().iter().any(|field| {
                            field.name == name
                                && field.kind == kind
                                && (kind != ScriptPropertyKind::Asset
                                    || target.is_none()
                                    || asset_kind == field.asset_kind)
                        })
                    })
            });
            (!active).then_some(UnusedReference {
                key,
                source,
                name,
                target,
                kind,
            })
        })
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        record: &ComponentRecord,
        editable: bool,
        matches: impl Fn(&[&str]) -> bool,
        mut choose_reference: impl FnMut(&mut egui::Ui, Reference<'_>, egui::Id) -> Option<ScriptValue>,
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
                                        record,
                                        &mut self.drafts,
                                        &mut choose_reference,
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
            let unused: Vec<_> = self
                .unused_references(record)
                .filter(|reference| matches(&reference.labels()))
                .collect();
            for kind in [
                ScriptPropertyKind::Entity,
                ScriptPropertyKind::Asset,
                ScriptPropertyKind::Prefab,
            ] {
                let mut heading = true;
                for reference in unused.iter().filter(|reference| reference.kind == kind) {
                    if heading {
                        ui.weak(reference.heading());
                        heading = false;
                    }
                    if reference.show(ui) {
                        edit = Some((reference.key.to_owned(), None));
                    }
                }
            }
            edit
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

pub(super) fn property_row<T>(
    ui: &mut egui::Ui,
    title: &str,
    tooltip: &str,
    toggle_label: bool,
    reset_enabled: bool,
    reset_help: String,
    value: impl FnOnce(&mut egui::Ui, egui::Response) -> T,
) -> (T, bool) {
    let wide = ui.available_width() >= 230.0;
    let label = |ui: &mut egui::Ui| {
        let label = egui::Label::new(title)
            .halign(egui::Align::Min)
            .sense(if toggle_label {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            });
        if wide {
            ui.add_sized([108.0, ui.spacing().interact_size.y], label.truncate())
        } else {
            ui.add(label.wrap())
        }
        .on_hover_text(tooltip)
    };
    let controls = |ui: &mut egui::Ui, label| {
        let mut bounds = ui.available_rect_before_wrap();
        bounds.set_height(ui.spacing().interact_size.y);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(bounds)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                let reset = ui
                    .add_enabled(reset_enabled, egui::Button::new("Reset").small())
                    .on_hover_text(&reset_help)
                    .on_disabled_hover_text(reset_help)
                    .clicked();
                let value = ui
                    .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        value(ui, label)
                    })
                    .inner;
                (value, reset)
            },
        )
        .inner
    };
    if wide {
        ui.horizontal(|ui| {
            let label = label(ui);
            controls(ui, label)
        })
        .inner
    } else {
        let label = label(ui);
        controls(ui, label)
    }
}

fn property(
    ui: &mut egui::Ui,
    field: &ScriptProperty,
    source: &AssetId,
    record: &ComponentRecord,
    drafts: &mut Drafts,
    choose_reference: &mut impl FnMut(&mut egui::Ui, Reference<'_>, egui::Id) -> Option<ScriptValue>,
) -> Option<(String, Option<ComponentValue>)> {
    let key = override_key(source, &field.name);
    let authored = record.fields().get(&key);
    let current = field.value(source, record);
    let stale = authored.is_some_and(|value| {
        ComponentValue::deserialize(value).map_or(true, |value| !field.accepts(&value))
    });
    let id = ui.make_persistent_id("script-property");
    let (value, reset) = property_row(
        ui,
        &field.label,
        field.description.as_deref().unwrap_or(&field.name),
        matches!(current, ComponentValue::Bool(_)),
        authored.is_some(),
        format!("Reset {} to its script default", field.label),
        |ui, label| match current {
            ComponentValue::Bool(mut value) => {
                if label.clicked() {
                    value = !value;
                }
                let checkbox = ui.checkbox(&mut value, "").labelled_by(label.id);
                (checkbox.changed() || label.clicked()).then_some(ComponentValue::Bool(value))
            }
            ComponentValue::Script(ScriptValue::Entity(value)) => {
                choose_reference(ui, Reference::Entity(value.as_deref()), label.id)
                    .map(ComponentValue::Script)
            }
            ComponentValue::Script(ScriptValue::Asset(value)) => choose_reference(
                ui,
                Reference::Asset(field.asset_kind?, value.as_ref()),
                label.id,
            )
            .map(ComponentValue::Script),
            ComponentValue::Script(ScriptValue::Prefab(value)) => {
                choose_reference(ui, Reference::Prefab(value.as_deref()), label.id)
                    .map(ComponentValue::Script)
            }
            current => drafts.show(ui, field, current, stale, id, label.id),
        },
    );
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
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(380.0, 850.0),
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
