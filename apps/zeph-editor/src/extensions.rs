use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use eframe::egui;
use serde::Serialize;
use zeph_render::Project;
use zeph_render::components::{
    ComponentFieldEdits, ComponentRecord, descriptor as component_schema,
};

pub mod package;
mod panel_id;
pub use panel_id::PanelId;

pub const API_VERSION: u32 = 2;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Action,
    Panel,
    PropertyEditor,
    Importer,
    Recipe,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Descriptor {
    pub owner: &'static str,
    pub version: u32,
    pub api: u32,
    pub default_enabled: bool,
    pub requires: &'static [Dependency],
    pub capabilities: &'static [Capability],
    pub contributions: &'static [Contribution],
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Dependency {
    pub owner: &'static str,
    pub version: u32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Contribution {
    pub id: &'static str,
    pub label: &'static str,
    pub role: ContributionRole,
}

pub struct ComponentWidgetContext<'a> {
    pub active: &'a ComponentRecord,
    pub selected: &'a [&'a ComponentRecord],
}

pub type DrawComponentWidget =
    fn(&mut egui::Ui, ComponentWidgetContext<'_>) -> Option<ComponentFieldEdits>;

pub struct PanelContext<'a> {
    pub project: &'a Project,
    pub scene: &'a str,
    pub selected_entity: Option<&'a str>,
    pub action: &'a dyn Fn(&str) -> Option<PanelAction>,
}

pub struct PanelAction {
    pub label: &'static str,
    pub unavailable: Option<&'static str>,
}

impl PanelContext<'_> {
    pub fn action_button(&self, ui: &mut egui::Ui, id: &str) -> bool {
        let Some(action) = (self.action)(id) else {
            return false;
        };
        let response = ui.add_enabled(
            action.unavailable.is_none(),
            egui::Button::new(action.label),
        );
        if let Some(reason) = action.unavailable {
            response.on_disabled_hover_text(reason);
            false
        } else {
            response.clicked()
        }
    }
}

pub type DrawPanel = fn(&mut egui::Ui, PanelContext<'_>) -> Option<&'static str>;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContributionRole {
    Action {
        operation: ActionOperation,
    },
    Panel {
        #[serde(skip)]
        draw: DrawPanel,
    },
    DockPanel {
        #[serde(skip)]
        draw: DrawPanel,
    },
    UniformScale {
        entity_prefix: &'static str,
    },
    ComponentWidget {
        component: &'static str,
        schema_version: u32,
        #[serde(skip)]
        draw: DrawComponentWidget,
    },
    GlbMeshImporter,
    Recipe {
        source: &'static str,
        target: &'static str,
    },
}

impl ContributionRole {
    fn capability(self) -> Capability {
        match self {
            Self::Action { .. } => Capability::Action,
            Self::Panel { .. } | Self::DockPanel { .. } => Capability::Panel,
            Self::UniformScale { .. } | Self::ComponentWidget { .. } => Capability::PropertyEditor,
            Self::GlbMeshImporter => Capability::Importer,
            Self::Recipe { .. } => Capability::Recipe,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionOperation {
    CreateCube {
        id_prefix: &'static str,
        name: &'static str,
    },
    RegisterRecipe {
        contribution: &'static str,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct ExtensionStatus {
    pub owner: &'static str,
    pub version: u32,
    pub requested: bool,
    pub active: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Registry {
    descriptors: &'static [Descriptor],
    status: Vec<ExtensionStatus>,
}

impl Registry {
    pub fn new(
        descriptors: &'static [Descriptor],
        supported: &[Capability],
        requested: &BTreeMap<String, bool>,
    ) -> Result<Self> {
        let owners = validate(descriptors)?;
        let mut dependencies = Vec::with_capacity(descriptors.len());
        let mut status = Vec::with_capacity(descriptors.len());
        for descriptor in descriptors {
            let mut reason = compatibility_issue(descriptor, supported);
            let mut required = Vec::with_capacity(descriptor.requires.len());
            for dependency in descriptor.requires {
                match owners.get(dependency.owner).copied() {
                    None => {
                        reason.get_or_insert_with(|| {
                            format!(
                                "Missing dependency {} v{}.",
                                dependency.owner, dependency.version
                            )
                        });
                    }
                    Some(index) if descriptors[index].version == dependency.version => {
                        required.push(index);
                    }
                    Some(index) => {
                        reason.get_or_insert_with(|| {
                            format!(
                                "Dependency {} requires v{}, found v{}.",
                                dependency.owner, dependency.version, descriptors[index].version
                            )
                        });
                    }
                }
            }
            dependencies.push(required);
            status.push(ExtensionStatus {
                owner: descriptor.owner,
                version: descriptor.version,
                requested: requested
                    .get(descriptor.owner)
                    .copied()
                    .unwrap_or(descriptor.default_enabled),
                active: false,
                reason,
            });
        }

        let mut visiting = Vec::new();
        let mut resolved = vec![false; descriptors.len()];
        for index in 0..descriptors.len() {
            resolve(
                index,
                &dependencies,
                &mut status,
                &mut visiting,
                &mut resolved,
            );
        }
        Ok(Self {
            descriptors,
            status,
        })
    }

    pub fn status(&self) -> &[ExtensionStatus] {
        &self.status
    }

    pub fn active(&self) -> impl Iterator<Item = &'static Contribution> + '_ {
        self.descriptors
            .iter()
            .zip(&self.status)
            .filter(|(_, status)| status.active)
            .flat_map(|(descriptor, _)| descriptor.contributions)
    }

    pub fn find(&self, id: &str) -> Option<&'static Contribution> {
        self.active().find(|contribution| contribution.id == id)
    }

    pub fn component_widget(&self, id: &str) -> Option<&'static Contribution> {
        self.active().find(|entry| matches!(entry.role, ContributionRole::ComponentWidget { component, .. } if component == id))
    }
}

fn validate(descriptors: &[Descriptor]) -> Result<BTreeMap<&'static str, usize>> {
    let mut owners = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut widgets = BTreeSet::new();
    for (index, descriptor) in descriptors.iter().enumerate() {
        let owner = descriptor.owner;
        ensure!(valid_segment(owner), "invalid extension owner {owner:?}");
        ensure!(descriptor.version > 0, "extension {owner} has version zero");
        ensure!(
            owners.insert(owner, index).is_none(),
            "duplicate extension owner {owner}"
        );

        let mut dependencies = BTreeSet::new();
        for dependency in descriptor.requires {
            ensure!(
                valid_segment(dependency.owner) && dependency.version > 0,
                "extension {owner} has an invalid dependency {dependency:?}"
            );
            ensure!(
                dependencies.insert(dependency.owner),
                "extension {owner} declares dependency {} more than once",
                dependency.owner
            );
        }

        let mut capabilities = BTreeSet::new();
        for &capability in descriptor.capabilities {
            ensure!(
                capabilities.insert(capability),
                "extension {owner} declares capability {capability:?} more than once"
            );
        }
        for contribution in descriptor.contributions {
            let id = contribution.id;
            ensure!(
                id.split_once('/')
                    .is_some_and(|(namespace, key)| namespace == owner && valid_segment(key)),
                "contribution {id:?} must use namespace {owner}/"
            );
            ensure!(ids.insert(id), "duplicate contribution ID {id}");
            ensure!(
                !contribution.label.trim().is_empty(),
                "contribution {id} needs a label"
            );
            let capability = contribution.role.capability();
            ensure!(
                capabilities.contains(&capability),
                "contribution {id} requires undeclared capability {capability:?}"
            );
            if matches!(contribution.role, ContributionRole::DockPanel { .. }) {
                ensure!(
                    PanelId::new(id).is_some(),
                    "dock panel ID {id:?} cannot be stored in a layout"
                );
            }
            if let ContributionRole::ComponentWidget {
                component,
                schema_version,
                ..
            } = contribution.role
            {
                ensure!(
                    component_schema(component)
                        .is_some_and(|schema| schema.version == schema_version),
                    "component widget {id} targets unsupported {component:?} v{schema_version}"
                );
                ensure!(
                    widgets.insert(component),
                    "multiple component widgets target {component:?}"
                );
            }
            if let ContributionRole::Action {
                operation:
                    ActionOperation::RegisterRecipe {
                        contribution: recipe,
                    },
            } = contribution.role
            {
                ensure!(
                    descriptor.contributions.iter().any(|candidate| {
                        candidate.id == recipe
                            && matches!(candidate.role, ContributionRole::Recipe { .. })
                    }),
                    "action {id} must reference a recipe contribution owned by {owner}, got {recipe:?}"
                );
            }
        }
    }
    Ok(owners)
}

fn valid_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes();
    let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    bytes.next().is_some_and(alphanumeric)
        && bytes.all(|byte| alphanumeric(byte) || matches!(byte, b'-' | b'_' | b'.'))
}

fn compatibility_issue(descriptor: &Descriptor, supported: &[Capability]) -> Option<String> {
    if descriptor.api != API_VERSION {
        return Some(format!(
            "Requires editor extension API v{}, host provides v{API_VERSION}.",
            descriptor.api
        ));
    }
    descriptor
        .capabilities
        .iter()
        .find(|capability| !supported.contains(capability))
        .map(|capability| format!("Host does not support capability {capability:?}."))
}

fn resolve(
    index: usize,
    dependencies: &[Vec<usize>],
    status: &mut [ExtensionStatus],
    visiting: &mut Vec<usize>,
    resolved: &mut [bool],
) {
    if resolved[index] {
        return;
    }
    if let Some(start) = visiting.iter().position(|&entry| entry == index) {
        let owner = status[index].owner;
        for &entry in &visiting[start..] {
            status[entry]
                .reason
                .get_or_insert_with(|| format!("Dependency cycle involving {owner}."));
        }
        return;
    }

    visiting.push(index);
    for &dependency in &dependencies[index] {
        resolve(dependency, dependencies, status, visiting, resolved);
        if !status[dependency].active {
            let owner = status[dependency].owner;
            status[index]
                .reason
                .get_or_insert_with(|| format!("Dependency {owner} is inactive."));
        }
    }
    visiting.pop();

    let entry = &mut status[index];
    if !entry.requested {
        entry
            .reason
            .get_or_insert_with(|| "Disabled in workspace settings.".to_owned());
    }
    entry.active = entry.reason.is_none();
    resolved[index] = true;
}

#[cfg(test)]
mod tests;
