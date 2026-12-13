use eframe::egui;
use serde::Deserialize;
use zeph_render::{
    components::ComponentRecord,
    script_properties::{ScriptAssetKind, ScriptPropertyKind, ScriptValue, split_override_key},
};

use super::Inspector;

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
        let kind = match self.kind {
            ScriptPropertyKind::Asset => "asset",
            ScriptPropertyKind::Prefab => "prefab",
            _ => "entity",
        };
        let details = format!("{name} ({source}, {target})");
        let id = ui.make_persistent_id(("unused-reference", self.key, kind, &self.target));
        ui.scope_builder(egui::UiBuilder::new().id(id), |ui| {
            ui.horizontal(|ui| {
                let clear = ui.small_button("Clear");
                let action = format!("Clear {kind} reference {details}");
                ui.ctx()
                    .accesskit_node_builder(clear.id, |node| node.set_label(action.clone()));
                let clicked = clear.on_hover_text(action).clicked();
                ui.add(egui::Label::new(&details).truncate())
                    .on_hover_text(details);
                clicked
            })
            .inner
        })
        .inner
    }
}

impl Inspector {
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

    pub(super) fn matches_unused(
        &self,
        record: &ComponentRecord,
        matches: impl Fn(&[&str]) -> bool,
    ) -> bool {
        self.unused_references(record)
            .any(|reference| matches(&reference.labels()))
    }

    pub(super) fn show_unused(
        &self,
        ui: &mut egui::Ui,
        record: &ComponentRecord,
        matches: impl Fn(&[&str]) -> bool,
    ) -> Option<String> {
        let unused: Vec<_> = self
            .unused_references(record)
            .filter(|reference| matches(&reference.labels()))
            .collect();
        let mut cleared = None;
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
                    cleared = Some(reference.key.to_owned());
                }
            }
        }
        cleared
    }
}
