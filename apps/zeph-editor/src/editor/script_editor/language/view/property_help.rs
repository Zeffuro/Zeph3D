use std::{
    cell::OnceCell,
    collections::BTreeMap,
    time::{Duration, Instant},
};

use serde_json::Value;
use zeph_render::{
    ANIMATION_COMPONENT_ID,
    editing::{EditSession, animation_state_field},
    script_properties::{RUNTIME_COMPONENT_ID, ScriptProperties},
};

use super::{
    Analysis, Language, ScriptDocument,
    property_ids::{Argument, argument},
};
use crate::editor::script_editor::language::protocol::Completion;

#[derive(Default)]
pub(in crate::editor::script_editor::language) struct Catalog {
    registered: OnceCell<Vec<Group>>,
    declarations: Option<(u64, Group)>,
    disk_refresh: Option<Instant>,
    animation: AnimationCatalog,
}

#[derive(Default)]
struct AnimationCatalog {
    scope: Option<(u64, String, zeph_asset::AssetId)>,
    state: OnceCell<Field>,
    assigned: BTreeMap<String, Vec<Field>>,
    all: Vec<Field>,
}

struct Group {
    id: String,
    title: String,
    fields: Vec<Field>,
}

struct Field {
    id: String,
    detail: String,
    read: bool,
    write: bool,
    text_value: bool,
    entity: bool,
}

impl Field {
    fn new(id: &str, schema: &Value, read: bool, write: bool) -> Self {
        let label = schema["label"].as_str().unwrap_or(id);
        let kind = &schema["kind"];
        let name = kind
            .as_str()
            .or_else(|| kind["type"].as_str())
            .unwrap_or("value");
        let access = match (read, write) {
            (true, true) => "Script read/write",
            (true, false) => "Script read only",
            _ => "Authoring only",
        };
        let mut detail = format!("{label} · {name}\n{access}");
        if let Some(description) = schema["description"].as_str() {
            detail.push_str(&format!("\n{description}"));
        }
        let range = schema["range"]
            .as_array()
            .or_else(|| schema["integer_range"].as_array());
        let bounds = range
            .and_then(|r| r.first().zip(r.get(1)))
            .or_else(|| kind.get("min").zip(kind.get("max")));
        if let Some((min, max)) = bounds {
            detail.push_str(&format!("\nRange {min} to {max}"));
        }
        if let Some(unit) = kind["units"].as_str().filter(|s| !s.is_empty()) {
            detail.push_str(&format!("\nUnits {}", unit.replace('_', " ")));
        }
        if let Some(default) = schema.get("default") {
            let value = default.get("value").unwrap_or(default).to_string();
            let value: String = value.chars().take(80).collect();
            detail.push_str(&format!("\nDefault {value}"));
        }
        Self {
            id: id.into(),
            detail,
            read,
            write,
            text_value: matches!(name, "string" | "entity" | "asset"),
            entity: name == "entity",
        }
    }

    fn available(&self, arg: &Argument<'_>) -> bool {
        (if arg.write { self.write } else { self.read })
            && arg.text_fields.is_none_or(|text| text == self.text_value)
            && (!arg.entity_refs || self.entity)
    }
}

fn registered() -> Vec<Group> {
    let schema = zeph_render::editing::property_schema();
    schema["types"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ty| {
            let fields = ty["fields"]
                .as_array()?
                .iter()
                .filter_map(|f| {
                    Some(Field::new(
                        f["id"].as_str()?,
                        f,
                        f["runtime"]["read"] == true,
                        f["runtime"]["write"] == true,
                    ))
                })
                .collect();
            Some(Group {
                id: ty["id"].as_str()?.into(),
                title: ty["label"].as_str()?.into(),
                fields,
            })
        })
        .collect()
}

impl Language {
    pub(in crate::editor::script_editor) fn set_animation_scope(
        &mut self,
        session: &EditSession,
        scene: &str,
        script: &zeph_asset::AssetId,
    ) {
        let catalog = &mut self.property_catalog.animation;
        if catalog
            .scope
            .as_ref()
            .is_some_and(|(revision, id, source)| {
                (*revision, id.as_str(), source) == (session.revision(), scene, script)
            })
        {
            return;
        }
        let fields = session.assigned_animation_fields(scene, script);
        catalog.all = merge_fields(fields.values().flatten());
        catalog.assigned = fields
            .iter()
            .map(|(name, fields)| (name.clone(), merge_fields(fields)))
            .collect();
        catalog.scope = Some((session.revision(), scene.to_owned(), script.clone()));
        if self.property_reply.is_some() {
            self.close_completions();
        }
        self.hover.clear();
    }

    fn property_groups(&mut self, open: &ScriptDocument) -> impl Iterator<Item = &Group> {
        let now = Instant::now();
        if self.property_catalog.declarations.as_ref().map(|(r, _)| *r) != Some(self.revision)
            || self
                .property_catalog
                .disk_refresh
                .is_some_and(|until| now >= until)
        {
            self.property_catalog.disk_refresh = None;
            let root = open.rust_crate_dir().map(|r| r.join("src/lib.rs"));
            let disk;
            let source = if let Some(path) = root.as_ref().filter(|p| **p != open.path) {
                let uri = url::Url::from_file_path(path).ok();
                if let Some(entry) = self
                    .overlays
                    .iter()
                    .find(|row| Some(&row.uri) == uri.as_ref())
                {
                    entry.text.as_ref()
                } else {
                    disk = rust_entry_source(open).unwrap_or_default();
                    self.property_catalog.disk_refresh = Some(now + Duration::from_secs(1));
                    &disk
                }
            } else {
                &open.text
            };
            let schema = if open.is_luau() {
                ScriptProperties::parse(source)
            } else {
                ScriptProperties::parse_rust(source)
            };
            let fields = schema
                .iter()
                .flat_map(|s| s.fields())
                .map(|field| {
                    Field::new(
                        &field.name,
                        &serde_json::json!(field),
                        true,
                        field.runtime_writable(),
                    )
                })
                .collect();
            self.property_catalog.declarations = Some((
                self.revision,
                Group {
                    id: RUNTIME_COMPONENT_ID.into(),
                    title: "Properties declared by this script".into(),
                    fields,
                },
            ));
        }
        self.property_catalog
            .registered
            .get_or_init(registered)
            .iter()
            .chain(self.property_catalog.declarations.iter().map(|(_, g)| g))
    }

    pub(super) fn complete_property_id(&mut self, open: &ScriptDocument, caret: usize) -> bool {
        let Some(arg) = argument(&open.text, caret, open.is_luau()) else {
            return false;
        };
        let prefix = &open.text[arg.range.start..caret];
        let completions = if arg.referenced {
            self.property_catalog.animation.candidates(&arg, prefix)
        } else {
            candidates(self.property_groups(open), &arg, prefix)
        };
        if arg.referenced && arg.component.is_none() && completions.is_empty() {
            return false;
        }
        self.close_completions();
        if !completions.is_empty() {
            self.completion_menu = true;
            self.selected = 0;
            self.property_reply = Some(Analysis {
                revision: self.revision,
                cursor: Some(caret),
                source: open.text.as_str().into(),
                tokens: vec![],
                completions,
            });
        }
        true
    }

    pub(super) fn property_at(&mut self, open: &ScriptDocument, caret: usize) -> Option<&str> {
        let arg = argument(&open.text, caret, open.is_luau())?;
        let id = &open.text[arg.range.clone()];
        if arg.referenced {
            let catalog = &self.property_catalog.animation;
            return if arg.component.is_none() {
                (id == ANIMATION_COMPONENT_ID).then_some("Animation State Machine")
            } else {
                Some(&catalog.fields(&arg).find(|field| field.id == id)?.detail)
            };
        }
        let group = self
            .property_groups(open)
            .find(|g| g.id == arg.component.unwrap_or(id))?;
        if arg.component.is_some() {
            Some(
                group
                    .fields
                    .iter()
                    .find(|f| f.id == id && (!arg.entity_refs || f.entity))?
                    .detail
                    .as_str(),
            )
        } else {
            Some(&group.title)
        }
    }
}

fn merge_fields<'a>(schemas: impl IntoIterator<Item = &'a Value>) -> Vec<Field> {
    let mut fields = BTreeMap::<String, Field>::new();
    for schema in schemas {
        let Some(id) = schema["id"].as_str() else {
            continue;
        };
        let field = Field::new(id, schema, schema["read"] == true, schema["write"] == true);
        if let Some(known) = fields.get_mut(id) {
            if !known.detail.contains(&field.detail) {
                known.detail.push_str("\n\n");
                known.detail.push_str(&field.detail);
            }
        } else {
            fields.insert(id.to_owned(), field);
        }
    }
    fields.into_values().collect()
}

impl AnimationCatalog {
    fn fields(&self, arg: &Argument<'_>) -> impl Iterator<Item = &Field> {
        let state = self.state.get_or_init(|| {
            let state = animation_state_field();
            Field::new(
                state["id"].as_str().expect("state field ID"),
                &state,
                true,
                false,
            )
        });
        let inputs = match arg.assigned_field {
            Some(field) => self.assigned.get(field).map_or(&[][..], Vec::as_slice),
            None => &self.all,
        };
        std::iter::once(state).chain(inputs)
    }

    fn candidates(&self, arg: &Argument<'_>, prefix: &str) -> Vec<Completion> {
        if arg.component.is_none() {
            return candidate(
                arg,
                prefix,
                ANIMATION_COMPONENT_ID,
                "Animation State Machine",
            )
            .into_iter()
            .collect();
        }
        self.fields(arg)
            .filter(|field| field.available(arg))
            .filter_map(|field| candidate(arg, prefix, &field.id, &field.detail))
            .collect()
    }
}

fn candidate(arg: &Argument<'_>, prefix: &str, id: &str, detail: &str) -> Option<Completion> {
    if !id.starts_with(prefix) {
        return None;
    }
    let bracket = arg
        .dot
        .filter(|_| id.contains('-') || super::lexical::reserved_word(id));
    Some(Completion {
        label: id.into(),
        detail: Some(detail.into()),
        text: if bracket.is_some() {
            format!("[\"{id}\"]")
        } else {
            id.into()
        },
        range: bracket.unwrap_or(arg.range.start)..arg.range.end,
    })
}

fn candidates<'a>(
    groups: impl Iterator<Item = &'a Group>,
    arg: &Argument<'_>,
    prefix: &str,
) -> Vec<Completion> {
    let mut items = Vec::new();
    let mut add = |id: &str, detail: &str| {
        items.extend(candidate(arg, prefix, id, detail));
    };
    for group in groups {
        if let Some(component) = arg.component {
            if group.id == component {
                for field in &group.fields {
                    if field.available(arg) {
                        add(&field.id, &field.detail);
                    }
                }
            }
        } else if group.fields.iter().any(|f| f.available(arg)) {
            add(&group.id, &group.title);
        }
    }
    items.sort_unstable_by(|a, b| a.label.cmp(&b.label));
    items
}

#[cfg(feature = "wasm")]
fn rust_entry_source(open: &ScriptDocument) -> Option<String> {
    use crate::editor::project_rust::sources;
    let project = open.rust_crate_dir()?.ancestors().nth(3)?;
    let entry = sources::path(project, &open.id, std::path::Path::new("lib.rs")).ok()?;
    sources::read_source(&entry).ok()
}

#[cfg(not(feature = "wasm"))]
fn rust_entry_source(_: &ScriptDocument) -> Option<String> {
    None
}
