use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    components::{ComponentValue, LUAU_SCRIPT_ID, WASM_SCRIPT_ID},
    editing::{EditCommand, EntityPropertyEdit},
};

use super::{Document, Editor, assets::BrowserKind, scene_entities, script_editor::SourceKind};

#[derive(Clone)]
struct NewScript {
    kind: SourceKind,
    name: String,
    error: Option<String>,
}

impl Default for NewScript {
    fn default() -> Self {
        let kind = if cfg!(feature = "luau") {
            SourceKind::Luau
        } else if cfg!(feature = "wasm") {
            SourceKind::Rust
        } else {
            SourceKind::Wgsl
        };
        Self {
            kind,
            name: String::new(),
            error: None,
        }
    }
}

#[cfg(all(test, feature = "luau"))]
mod tests {
    use super::*;

    #[test]
    fn new_script_creates_shader_and_keeps_gameplay_unattached_until_a_hierarchy_drop() -> Result<()>
    {
        let project = tempfile::tempdir()?;
        let root = project.path();
        std::fs::write(
            root.join("project.json"),
            br#"{
            "version":1,"title":"Project","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"actor","name":"Actor"}]}}]
        }"#,
        )?;
        let ctx = egui::Context::default();
        let (document, session) = Document::load(root)?;
        let mut editor = Editor::new(&ctx, None, document, session, root);
        let before = editor.session.manifest_json()?;
        let frame = |editor: &mut Editor, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        editor.new_script_menu(ui);
                        editor.hierarchy(ui);
                    });
                },
            )
        };
        let press = |pos, pressed| egui::Event::PointerButton {
            button: egui::PointerButton::Primary,
            pressed,
            pos,
            modifiers: egui::Modifiers::NONE,
        };
        let click = |editor: &mut Editor, point| {
            frame(
                editor,
                vec![egui::Event::PointerMoved(point), press(point, true)],
            );
            frame(editor, vec![press(point, false)]);
        };
        let toolbar = frame(&mut editor, Vec::new());
        click(&mut editor, text_position(&toolbar, "New Script…")?);
        let menu = frame(&mut editor, Vec::new());
        click(&mut editor, text_position(&menu, "Surface Shader (WGSL)")?);
        let shader = frame(&mut editor, Vec::new());
        click(&mut editor, text_position(&shader, "Shader name")?);
        let named = frame(&mut editor, vec![egui::Event::Text("patrol-ink".into())]);
        click(&mut editor, text_position(&named, "Create Shader")?);
        assert_eq!(
            std::fs::read_to_string(root.join("assets/shader/patrol-ink.wgsl"))?,
            zeph_render::project_shaders::STARTER
        );
        assert_eq!(editor.session.manifest_json()?, before);
        let toolbar = frame(&mut editor, Vec::new());
        click(&mut editor, text_position(&toolbar, "New Script…")?);
        let menu = frame(&mut editor, Vec::new());
        click(&mut editor, text_position(&menu, "Script name")?);
        let named = frame(&mut editor, vec![egui::Event::Text("patrol".into())]);
        click(&mut editor, text_position(&named, "Create Script")?);
        assert_eq!(editor.session.manifest_json()?, before);
        assert!(root.join("assets/script/patrol.luau").is_file());

        let id = AssetId::parse("script/patrol")?;
        let asset = editor
            .assets
            .script_drag_asset(&id)
            .context("Created asset")?;
        let widgets = frame(&mut editor, Vec::new());
        let point = text_position(&widgets, "Actor")?;
        egui::DragAndDrop::set_payload(&ctx, asset);
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(point), press(point, true)],
        );
        frame(&mut editor, vec![press(point, false)]);
        let scene = scene_entities(&editor.session, "main").context("Entity scene")?;
        let script = scene.entities[0]
            .components
            .get(LUAU_SCRIPT_ID)
            .context("Script component")?;
        assert_eq!(
            script.field(script.field_descriptor("source").unwrap()),
            ComponentValue::Reference(id.to_string())
        );
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, before);
        assert!(root.join("assets/script/patrol.luau").is_file());
        Ok(())
    }

    fn text_position(output: &egui::FullOutput, label: &str) -> Result<egui::Pos2> {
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
            .with_context(|| format!("Find {label}"))
    }
}

impl Editor {
    pub(super) fn new_script_menu(&mut self, ui: &mut egui::Ui) {
        let project = self.document.as_ref().map(Document::root);
        let editable =
            project.is_some() && !self.play.active() && !self.session.has_active_transaction();
        let id = ui.make_persistent_id(("new-project-script", project));
        ui.add_enabled_ui(editable, |ui| {
            let response = ui.button("New Script…");
            let popup = egui::Popup::from_toggle_button_response(&response)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            let opening = response.clicked() && !popup.is_open();
            popup.show(|ui| {
                let mut draft = ui
                    .data(|data| data.get_temp::<NewScript>(id))
                    .unwrap_or_default();
                ui.horizontal_wrapped(|ui| {
                    if cfg!(feature = "luau") {
                        ui.selectable_value(&mut draft.kind, SourceKind::Luau, "Luau");
                    }
                    if cfg!(feature = "wasm") {
                        ui.selectable_value(&mut draft.kind, SourceKind::Rust, "Rust");
                    }
                    ui.selectable_value(&mut draft.kind, SourceKind::Wgsl, "Surface Shader (WGSL)");
                });
                let input = ui.add(
                    egui::TextEdit::singleline(&mut draft.name)
                        .hint_text(if draft.kind == SourceKind::Wgsl {
                            "Shader name"
                        } else {
                            "Script name"
                        })
                        .desired_width(200.0)
                        .char_limit(248),
                );
                if opening {
                    input.request_focus();
                }
                if input.changed() {
                    draft.error = None;
                }
                let create = ui.add_enabled(
                    !draft.name.trim().is_empty(),
                    egui::Button::new(if draft.kind == SourceKind::Wgsl {
                        "Create Shader"
                    } else {
                        "Create Script"
                    }),
                );
                if create.clicked()
                    || create.enabled()
                        && input.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    match self.create_unattached_script(draft.name.trim(), draft.kind) {
                        Ok(()) => {
                            ui.data_mut(|data| data.remove::<NewScript>(id));
                            ui.close();
                            return;
                        }
                        Err(error) => draft.error = Some(format!("{error:#}")),
                    }
                }
                if let Some(error) = &draft.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.data_mut(|data| data.insert_temp(id, draft));
            });
        });
    }

    pub(super) fn create_unattached_script(&mut self, name: &str, kind: SourceKind) -> Result<()> {
        self.ensure_editing()?;
        ensure!(self.document.is_some(), "Open a project first");
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let asset = match kind {
            SourceKind::Rust => {
                #[cfg(feature = "wasm")]
                {
                    self.open_project_rust_script(name, true)?
                }
                #[cfg(not(feature = "wasm"))]
                anyhow::bail!("This editor build has no Rust script support");
            }
            SourceKind::Luau => {
                ensure!(
                    cfg!(feature = "luau"),
                    "This editor build has no Luau support"
                );
                let asset = self.assets.create_script(name)?;
                self.script_editor.open(&self.assets, asset.clone())?;
                asset
            }
            SourceKind::Wgsl => {
                let id = self.assets.create_shader(&mut self.session, name)?;
                self.script_editor.open(&self.assets, id.clone())?;
                id
            }
        };
        self.script_editor.reveal_created_file();
        self.status = format!("Created {asset}");
        self.error = None;
        Ok(())
    }

    pub(super) fn attach_dropped_script(&mut self, target: &str, asset: &AssetId) -> Result<()> {
        let payload = self
            .assets
            .script_drag_asset(asset)
            .context("Script is no longer available")?;
        let component = match payload.kind {
            BrowserKind::Script if cfg!(feature = "luau") => LUAU_SCRIPT_ID,
            BrowserKind::Plugin if cfg!(feature = "wasm") => WASM_SCRIPT_ID,
            _ => anyhow::bail!("This editor build does not support {asset}"),
        };
        let entity = scene_entities(&self.session, &self.selected)
            .and_then(|scene| scene.entities.iter().find(|entity| entity.id == target))
            .context("Choose a scene entity to attach the script")?;
        let record = entity.components.get(component);
        if let Some(record) = record
            && let Some(field) = record.field_descriptor("source")
            && let ComponentValue::Reference(current) = record.field(field)
        {
            ensure!(
                current == asset.as_str(),
                "Replace the current script in Inspector"
            );
            return Ok(());
        }
        let command = |property| EditCommand::SetEntityProperty {
            scene: self.selected.clone(),
            entities: vec![target.to_owned()],
            property,
        };
        let add = record.is_none().then(|| {
            command(EntityPropertyEdit::ComponentPresence {
                component: component.to_owned(),
                present: true,
            })
        });
        let assign = command(EntityPropertyEdit::Component {
            component: component.to_owned(),
            property: "source".into(),
            value: Some(ComponentValue::Reference(asset.to_string())),
        });
        self.apply_entity_edit_batch(add.into_iter().chain([assign]), Some(target))?;
        self.status = format!("Attached {asset} to {target}");
        Ok(())
    }
}
