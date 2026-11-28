use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::{MAX_RECIPE_PACKAGES, PackagePlan, RecipePackage, editing::EditCommand};

use super::Editor;

pub(super) const INSTALL_RECIPE_PACKAGE: &str = "install_recipe_package";
pub(super) const INSTALL_RECIPE_PACKAGES: &str = "install_recipe_packages";

#[derive(Default)]
pub(super) struct Browser {
    path: String,
    preview: Option<Preview>,
}

struct Preview {
    revision: u64,
    result: Result<(Vec<RecipePackage>, Vec<PackagePlan>), String>,
}

impl Browser {
    pub(super) fn clear_preview(&mut self) {
        self.preview = None;
    }

    fn preview(&self, revision: u64) -> Option<&Preview> {
        self.preview
            .as_ref()
            .filter(|preview| preview.revision == revision)
    }
}

impl Editor {
    fn ensure_package_preview_available(&self) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        Ok(())
    }

    pub(super) fn preview_recipe_package(&self, package: &RecipePackage) -> Result<PackagePlan> {
        self.ensure_package_preview_available()?;
        self.session.preview_recipe_package(package)
    }

    pub(super) fn load_recipe_package_preview(
        &self,
        path: &Path,
    ) -> Result<(RecipePackage, PackagePlan)> {
        self.ensure_package_preview_available()?;
        let package = self.load_recipe_package(path)?;
        let plan = self.session.preview_recipe_package(&package)?;
        Ok((package, plan))
    }

    fn load_recipe_package(&self, path: &Path) -> Result<RecipePackage> {
        if path.is_absolute() {
            RecipePackage::load(path)
        } else {
            let root = self
                .document
                .as_ref()
                .context("No document is open")?
                .root();
            RecipePackage::load(&root.join(path))
        }
    }

    pub(super) fn load_recipe_packages(&self, paths: &[PathBuf]) -> Result<Vec<RecipePackage>> {
        self.ensure_package_preview_available()?;
        ensure!(
            (1..=MAX_RECIPE_PACKAGES).contains(&paths.len()),
            "select between 1 and {MAX_RECIPE_PACKAGES} recipe packages"
        );
        paths
            .iter()
            .map(|path| self.load_recipe_package(path))
            .collect()
    }

    pub(super) fn preview_recipe_packages(
        &self,
        packages: &[RecipePackage],
    ) -> Result<Vec<PackagePlan>> {
        self.ensure_package_preview_available()?;
        self.session.preview_recipe_packages(packages)
    }

    pub(super) fn recipe_package_arguments(&self, action: &str) -> Option<Value> {
        let packages = self
            .recipe_packages
            .preview(self.session.revision())
            .and_then(|preview| preview.result.as_ref().ok())
            .map_or(&[][..], |(packages, _)| packages.as_slice());
        match action {
            INSTALL_RECIPE_PACKAGE => Some(match packages {
                [package] => json!({"package": package}),
                _ => json!({"package": {}}),
            }),
            INSTALL_RECIPE_PACKAGES => Some(json!({"packages": packages})),
            _ => None,
        }
    }

    pub(super) fn recipe_package_browser(&mut self, ui: &mut egui::Ui, editable: bool) {
        ui.separator();
        ui.strong("Packages");
        let pins = self.session.project().recipe_packages();
        if pins.is_empty() {
            ui.weak("No packages installed");
        } else {
            for (id, pin) in pins {
                ui.label(format!("{id} v{}", pin.version));
            }
        }

        let revision = self.session.revision();
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal_wrapped(|ui| {
                let path = ui.add(
                    egui::TextEdit::multiline(&mut self.recipe_packages.path)
                        .hint_text("One package manifest path per line")
                        .desired_rows(2)
                        .char_limit(32_768)
                        .desired_width(200.0),
                );
                if path.changed() {
                    self.recipe_packages.clear_preview();
                }
                let paths = self
                    .recipe_packages
                    .path
                    .lines()
                    .map(str::trim)
                    .filter(|path| !path.is_empty());
                let mut count = paths.clone();
                let has_path = count.next().is_some();
                let label = if count.next().is_some() {
                    "Validate package set"
                } else {
                    "Validate package"
                };
                if ui.add_enabled(has_path, egui::Button::new(label)).clicked() {
                    let paths = paths.map(PathBuf::from).collect::<Vec<_>>();
                    let result = self.load_recipe_packages(&paths).and_then(|packages| {
                        let plans = self.preview_recipe_packages(&packages)?;
                        Ok((packages, plans))
                    });
                    self.recipe_packages.preview = Some(Preview {
                        revision,
                        result: result.map_err(|error| format!("{error:#}")),
                    });
                }
            });

            let Some(preview) = self.recipe_packages.preview(revision) else {
                return;
            };
            let plans = match &preview.result {
                Ok((_, plans)) => plans,
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    return;
                }
            };
            for plan in plans {
                ui.label(format!("Validated {} v{}", plan.id, plan.version));
                if let Some(version) = plan.installed_version {
                    ui.label(format!("Installed version {version}"));
                }
                ui.label(plan.recipes.join(", "));
                ui.label(format!(
                    "{} recipe placements to refresh, {} conflicts",
                    plan.refreshed, plan.conflicts
                ));
            }

            if !plans.iter().any(|plan| plan.changed) {
                ui.weak("Selected packages are already installed");
                return;
            }
            let label = match plans.as_slice() {
                [plan] if plan.installed_version.is_some() => "Upgrade package",
                [_] => "Install package",
                _ => "Install package set",
            };
            if ui.button(label).clicked()
                && let Some(Preview {
                    result: Ok((packages, _)),
                    ..
                }) = self.recipe_packages.preview.take()
            {
                self.execute(EditCommand::InstallRecipePackages { packages });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Document;

    fn geometry_document() -> Result<(tempfile::TempDir, Editor)> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join("project.json"),
            br#"{
                "version":1,"title":"Project","default_scene":"triangle",
                "scenes":[{"id":"triangle","title":"Triangle","background":[0,0,0],
                    "geometry":{"type":"triangle"}}]
            }"#,
        )?;
        let (document, session) = Document::load(root.path())?;
        let mut editor = Editor::from_session(session, root.path(), None);
        editor.document = Some(document);
        Ok((root, editor))
    }

    fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
            _ => None,
        }
    }

    fn click(ctx: &egui::Context, editor: &mut Editor, label: &str) -> Result<()> {
        let draw = |editor: &mut Editor, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| editor.prefab_browser(ui),
            )
        };
        let pos = draw(editor, vec![])
            .shapes
            .iter()
            .find_map(|entry| text_position(&entry.shape, label))
            .with_context(|| format!("{label} button is missing"))?;
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(editor, vec![egui::Event::PointerMoved(pos), button(true)]);
        draw(editor, vec![button(false)]);
        Ok(())
    }

    #[test]
    fn prefab_dock_validates_package_on_geometry_only_document() -> Result<()> {
        let (root, mut editor) = geometry_document()?;
        let before = editor.session.manifest_json()?;
        std::fs::write(root.path().join("broken.zephpackage.json"), b"{")?;
        editor.recipe_packages.path = "broken.zephpackage.json".into();
        click(&egui::Context::default(), &mut editor, "Validate package")?;
        let preview = editor
            .recipe_packages
            .preview(0)
            .context("Validation did not run")?;
        let error = preview
            .result
            .as_ref()
            .err()
            .context("Malformed package was accepted")?;
        assert!(error.contains("broken.zephpackage.json"), "{error}");
        assert_eq!(editor.session.revision(), 0);
        assert_eq!(editor.session.manifest_json()?, before);
        Ok(())
    }

    #[test]
    fn prefab_dock_validates_and_commits_a_multiline_package_set() -> Result<()> {
        let (root, mut editor) = geometry_document()?;
        let before = editor.session.manifest_json()?;
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/source");
        let names = [
            "marker-variants.zephpackage.json",
            "marker-kit.zephpackage.json",
        ];
        for name in names {
            std::fs::copy(source.join(name), root.path().join(name))?;
        }
        editor.recipe_packages.path = names.join("\n\n");
        let ctx = egui::Context::default();
        click(&ctx, &mut editor, "Validate package set")?;
        assert_eq!(editor.session.manifest_json()?, before);
        let (_, plans) = editor
            .recipe_packages
            .preview(0)
            .unwrap()
            .result
            .as_ref()
            .unwrap();
        assert_eq!(plans.len(), 2);
        click(&ctx, &mut editor, "Install package set")?;
        assert_eq!(editor.session.revision(), 1);
        assert_eq!(
            editor.session.project().recipe_packages()["marker-variants"].dependencies["marker-kit"],
            1
        );
        editor.session.execute(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, before);
        Ok(())
    }
}
