use eframe::egui;
use zeph_render::{
    PrefabProperty, PropertyOrigin,
    editing::{EditCommand, EntityPropertyEdit},
};

use super::SelectionView;
use crate::editor::workbench_inspector::{
    PropertyAction, PropertyRowOptions, PropertyRowOrigin, property_row_with,
};

#[derive(Clone, Copy, Default)]
pub(super) struct Origins {
    authored: bool,
    inherited: bool,
    overridden: bool,
}

impl Origins {
    pub(super) fn row(self) -> Option<PropertyRowOrigin> {
        match (self.authored, self.inherited, self.overridden) {
            (_, false, false) => None,
            (false, true, false) => Some(PropertyRowOrigin::Inherited),
            (false, false, true) => Some(PropertyRowOrigin::Override),
            _ => Some(PropertyRowOrigin::Mixed),
        }
    }

    pub(super) fn can_revert(self) -> bool {
        self.overridden
    }
}

impl SelectionView<'_> {
    pub(super) fn prefab_component_row(
        &self,
        ui: &mut egui::Ui,
        component: &str,
        editable: bool,
    ) -> Option<EditCommand> {
        let property = PrefabProperty::Component {
            component: component.into(),
        };
        self.origins(&property).row()?;
        let label =
            zeph_render::components::descriptor(component).map_or(component, |schema| schema.label);
        self.prefab_row(
            ui,
            &format!("{label} source"),
            property,
            "Restore the entire component and its fields from the prefab.",
            editable,
            |_, _| {},
        )
        .1
    }

    pub(super) fn origins(&self, property: &PrefabProperty) -> Origins {
        let mut origins = Origins::default();
        for layer in &self.layers {
            match layer.origin(property) {
                PropertyOrigin::Authored => origins.authored = true,
                PropertyOrigin::Inherited => origins.inherited = true,
                PropertyOrigin::Override => origins.overridden = true,
            }
        }
        origins
    }

    pub(super) fn revert(&self, property: PrefabProperty) -> Option<EditCommand> {
        let entities: Vec<_> = self
            .entities
            .iter()
            .zip(&self.layers)
            .filter(|(_, layer)| layer.origin(&property) == PropertyOrigin::Override)
            .map(|(entity, _)| entity.id.clone())
            .collect();
        (!entities.is_empty()).then(|| EditCommand::SetEntityProperty {
            scene: self.scene.to_owned(),
            entities,
            property: EntityPropertyEdit::RevertPrefab {
                properties: vec![property],
            },
        })
    }

    pub(super) fn prefab_row<T>(
        &self,
        ui: &mut egui::Ui,
        title: &str,
        property: PrefabProperty,
        help: &str,
        editable: bool,
        contents: impl FnOnce(&mut egui::Ui, egui::Id) -> T,
    ) -> (T, Option<EditCommand>) {
        let origins = self.origins(&property);
        let (value, revert) = property_row_with(
            ui,
            title,
            PropertyRowOptions {
                origin: origins.row(),
                action: origins.can_revert().then_some(PropertyAction {
                    label: "Revert",
                    enabled: editable,
                    help: if editable {
                        help
                    } else {
                        "Finish the current edit before reverting prefab properties."
                    },
                }),
                ..Default::default()
            },
            |ui, label| contents(ui, label.id),
        );
        (value, revert.then(|| self.revert(property)).flatten())
    }
}
