use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    Project, Scene,
    editing::{EditCommand, RuntimeUiStarter},
};
use zeph_ui::Layer;

use crate::editor::{Editor, assets::STARTER_FONT};

use super::{CREATE_RUNTIME_UI, LINK_RUNTIME_UI};

pub(in crate::editor) fn default_document_name(scene: &str) -> String {
    let prefix = scene.get(..245).unwrap_or(scene);
    format!("{prefix}-ui")
}

pub(super) struct Draft {
    scene: String,
    name: String,
    template: Template,
    page: String,
    start_scene: Option<String>,
    source_scene: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Template {
    Blank,
    Hud,
    Controls,
    Title,
    Shared,
}

impl Draft {
    pub(super) fn new(scene: &str) -> Self {
        Self {
            scene: scene.to_owned(),
            name: default_document_name(scene),
            template: Template::Blank,
            page: "main".into(),
            start_scene: None,
            source_scene: None,
            error: None,
        }
    }

    pub(super) fn is_for(&self, scene: &str) -> bool {
        self.scene == scene
    }

    fn form(&mut self, ui: &mut egui::Ui, scenes: &[Scene]) -> bool {
        ui.heading("Attach UI");
        if let Some(scene) = scenes.iter().find(|scene| scene.id == self.scene) {
            ui.label(&scene.title);
        }
        let target = self.scene.clone();
        let sources = scenes
            .iter()
            .filter(move |scene| scene.id != target && scene.has_runtime_ui());
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.template, Template::Blank, "Blank");
            ui.radio_value(&mut self.template, Template::Hud, "HUD Overlay");
            ui.radio_value(&mut self.template, Template::Controls, "HUD with Controls");
            ui.radio_value(&mut self.template, Template::Title, "Title Screen");
            if sources.clone().next().is_some() {
                ui.radio_value(&mut self.template, Template::Shared, "Use existing");
            }
        });
        if self.template == Template::Shared {
            return self.choose_shared_document(ui, sources);
        }
        if sources.clone().next().is_some() {
            ui.weak("Create a new document for this scene, or choose Use existing to share one.");
        }
        let label = ui.label("Document name");
        let changed = ui
            .add(egui::TextEdit::singleline(&mut self.name).desired_width(ui.available_width()))
            .labelled_by(label.id)
            .changed();
        self.name.make_ascii_lowercase();
        ui.weak("Lowercase letters, digits, hyphens or underscores.");

        let page_changed = match self.template {
            Template::Blank => {
                let label = ui.label("Startup page ID");
                let changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.page)
                            .desired_width(ui.available_width()),
                    )
                    .labelled_by(label.id)
                    .changed();
                self.page.make_ascii_lowercase();
                changed
            }
            Template::Title => {
                ui.weak("Includes editable Title, Credits and Settings pages.");
                self.choose_start_scene(ui, scenes);
                false
            }
            Template::Controls => {
                ui.weak("Adds Pause and Controls pages. Run externally to test rebinding.");
                false
            }
            Template::Hud | Template::Shared => false,
        };
        if changed || page_changed {
            self.error = None;
        }
        let validation = self.command().err();
        if let Some(error) = &validation {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        } else if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_enabled(validation.is_none(), egui::Button::new("Create & Attach"))
            .clicked()
    }

    fn choose_shared_document<'a>(
        &mut self,
        ui: &mut egui::Ui,
        sources: impl Iterator<Item = &'a Scene> + Clone,
    ) -> bool {
        let label = |scene: &Scene| {
            format!(
                "{} / {}",
                scene.title,
                scene.runtime_ui_id().expect("attached scene")
            )
        };
        let current = sources
            .clone()
            .find(|scene| self.source_scene.as_deref() == Some(scene.id.as_str()));
        let prompt = ui.label("Scene with the UI you want to share");
        egui::ComboBox::from_id_salt("shared-ui-source")
            .width(ui.available_width())
            .truncate()
            .selected_text(current.map_or_else(|| "Choose a scene".into(), label))
            .show_ui(ui, |ui| {
                for scene in sources {
                    ui.selectable_value(
                        &mut self.source_scene,
                        Some(scene.id.clone()),
                        label(scene),
                    );
                }
            })
            .response
            .labelled_by(prompt.id);
        ui.weak("Both scenes use this document. Widget edits appear in every scene that uses it.");
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_enabled(current.is_some(), egui::Button::new("Link document"))
            .clicked()
    }

    fn choose_start_scene(&mut self, ui: &mut egui::Ui, scenes: &[Scene]) {
        let title = |scene: &Scene| format!("{} ({})", scene.title, scene.id);
        let current_scene = self.scene.as_str();
        let targets = scenes
            .iter()
            .filter(|scene| scene.id != current_scene && start_action(&scene.id).is_ok());
        let selected = targets
            .clone()
            .find(|scene| self.start_scene.as_deref() == Some(scene.id.as_str()));
        if selected.is_none() {
            self.start_scene = None;
        }
        let label = ui.label("Start target (optional)");
        egui::ComboBox::from_id_salt("runtime-ui-starter-target")
            .width(ui.available_width())
            .truncate()
            .selected_text(selected.map_or_else(|| "No Start button".into(), title))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(self.start_scene.is_none(), "No Start button")
                    .clicked()
                {
                    self.start_scene = None;
                }
                for scene in targets {
                    let active = self.start_scene.as_deref() == Some(scene.id.as_str());
                    if ui.selectable_label(active, title(scene)).clicked() {
                        self.start_scene = Some(scene.id.clone());
                    }
                }
            })
            .response
            .labelled_by(label.id);
    }

    fn command(&self) -> Result<EditCommand> {
        if self.template == Template::Shared {
            return Ok(EditCommand::LinkRuntimeUi {
                scene: self.scene.clone(),
                source_scene: self
                    .source_scene
                    .clone()
                    .context("Choose a scene with runtime UI")?,
            });
        }
        let name = self.name.trim();
        ensure!(
            !name.contains('/'),
            "Enter a document name using lowercase letters, digits, hyphens or underscores"
        );
        let starter = match self.template {
            Template::Blank => RuntimeUiStarter::Blank {
                page: Layer::named(self.page.trim())?,
            },
            Template::Title => RuntimeUiStarter::Title {
                start_scene: self.start_scene.clone(),
            },
            Template::Hud => RuntimeUiStarter::Hud,
            Template::Controls => RuntimeUiStarter::Controls,
            Template::Shared => unreachable!("already linked"),
        };
        Ok(EditCommand::CreateRuntimeUi {
            scene: self.scene.clone(),
            document: AssetId::parse(format!("ui/{name}"))?,
            font: AssetId::parse(STARTER_FONT)?,
            starter,
        })
    }
}

pub(super) fn attachment_summary(
    ui: &mut egui::Ui,
    scene: &Scene,
    document: &AssetId,
    project: &Project,
) {
    let mut others = project.scenes.iter().filter(|candidate| {
        candidate.id != scene.id && candidate.runtime_ui_id() == Some(document)
    });
    ui.weak(super::attachment::summary(scene));
    if let Some(first) = others.next() {
        let titles = std::iter::once(first)
            .chain(others)
            .map(|scene| scene.title.as_str())
            .collect::<Vec<_>>();
        ui.weak(format!("Shared with {}", titles.join(", ")));
    }
}

impl Editor {
    pub(super) fn runtime_ui_starter_panel(&mut self, ui: &mut egui::Ui) {
        let scene = super::super::lighting::scene(&self.session, &self.selected);
        if let Some(scene) = scene {
            ui.weak(super::attachment::summary(scene));
        }
        if let Some(reason) = self.runtime_ui_creation_unavailable() {
            ui.label(reason);
            return;
        }
        if scene.is_some_and(Scene::has_runtime_ui) && ui.button("Back to UI Document").clicked() {
            self.ui_authoring.creation = None;
            return;
        }

        let draft = &mut self.ui_authoring.creation;
        if draft
            .as_ref()
            .is_none_or(|draft| draft.scene != self.selected)
        {
            *draft = Some(Draft::new(&self.selected));
        }
        let draft = draft.as_mut().expect("runtime UI creation draft");
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let pressed = egui::ScrollArea::vertical()
            .id_salt("runtime-ui-create")
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    draft.form(ui, &self.session.project().scenes)
                })
                .inner
            })
            .inner;
        if pressed {
            let result = draft.command().and_then(|command| {
                let action = if matches!(command, EditCommand::LinkRuntimeUi { .. }) {
                    LINK_RUNTIME_UI
                } else {
                    CREATE_RUNTIME_UI
                };
                self.invoke_action(action, Some(command))
            });
            if let Err(error) = result
                && let Some(draft) = &mut self.ui_authoring.creation
            {
                draft.error = Some(format!("{error:#}"));
            }
        }
    }

    pub(in crate::editor) fn runtime_ui_creation_unavailable(&self) -> Option<&'static str> {
        if self.document.is_none() {
            return Some("Open a project manifest to create runtime UI");
        }
        let Some(scene) = super::super::lighting::scene(&self.session, &self.selected) else {
            return Some("Select a scene to create runtime UI");
        };
        if scene.has_runtime_ui_override() {
            if scene.runtime_ui_mode() == zeph_render::RuntimeUiMode::Override {
                return Some("This scene already has runtime UI");
            }
            return Some(
                "Choose Local UI override in Scene Settings to use the scene’s UI document.",
            );
        }
        if scene.entities().is_none() {
            return Some("Open an authored entity scene to create runtime UI");
        }
        None
    }

    pub(in crate::editor) fn prepare_runtime_ui_creation(
        &mut self,
        scene: &str,
        document: &AssetId,
        font: &AssetId,
        starter: &RuntimeUiStarter,
    ) -> Result<()> {
        let project = self.session.project();
        project.validate_runtime_ui_creation(scene, document)?;
        if let RuntimeUiStarter::Title {
            start_scene: Some(target),
        } = starter
        {
            ensure!(target != scene, "Choose another scene as the Start target");
            project.scene_index(Some(target))?;
            start_action(target)?;
        }
        self.prepare_runtime_ui_font(font)
    }

    pub(in crate::editor) fn prepare_runtime_ui_font(&mut self, font: &AssetId) -> Result<()> {
        let root = self
            .document
            .as_ref()
            .context("No project manifest is open")?
            .project_root_identity();
        self.assets.ensure_starter_font(root, font)
    }
}

fn start_action(scene: &str) -> Result<AssetId> {
    AssetId::parse(format!("scene/start/{scene}"))
}
