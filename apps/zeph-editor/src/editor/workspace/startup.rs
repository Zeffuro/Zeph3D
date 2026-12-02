use std::path::PathBuf;

use eframe::{egui, egui_wgpu};
use zeph_render::{editing::EditSession, is_project_descriptor};

use super::{
    Document, EditorApp, LiveControl,
    help::{DOCUMENTATION_URL, GITHUB_URL, Help},
    recents::{RecentProject, RecentProjects},
    theme,
};

mod activity;
pub(super) mod project;
use activity::ProjectOpening;
pub(super) use activity::{ProjectActivity, ProjectLoad, check_recent_manifest};
use project::{NewProject, path_from_field};

pub(super) fn take_project_drop(ctx: &egui::Context) -> Option<PathBuf> {
    ctx.input_mut(|input| {
        let [file] = input.raw.dropped_files.as_mut_slice() else {
            return None;
        };
        if !file.path.as_deref().is_some_and(is_project_descriptor) {
            return None;
        }
        let path = file.path.take();
        input.raw.dropped_files.clear();
        path
    })
}

pub(crate) struct LaunchApp {
    screen: Screen,
    render_state: Option<egui_wgpu::RenderState>,
    control: Option<LiveControl>,
    #[cfg(target_os = "linux")]
    wayland_file_drops: Option<super::super::assets::WaylandFileDrops>,
}

enum Screen {
    Projects(Box<Projects>),
    Editing(Box<EditorApp>),
}

impl LaunchApp {
    pub(crate) fn new(
        context: &eframe::CreationContext<'_>,
        opening: Option<(Document, EditSession)>,
        startup_path: Option<PathBuf>,
        state_directory: Option<PathBuf>,
        live_control: bool,
    ) -> Self {
        let render_state = context.wgpu_render_state.clone();
        let recents = RecentProjects::load(state_directory);
        let screen = match opening {
            Some((document, session)) => {
                let mut app = open_editor(
                    &context.egui_ctx,
                    render_state.clone(),
                    recents,
                    document,
                    session,
                );
                if live_control {
                    app.enable_stdio_control(context.egui_ctx.clone());
                }
                Screen::Editing(Box::new(app))
            }
            None => show_projects(
                &context.egui_ctx,
                recents,
                startup_path,
                render_state.as_ref(),
            ),
        };
        Self {
            screen,
            render_state,
            control: None,
            #[cfg(target_os = "linux")]
            wayland_file_drops: super::super::assets::WaylandFileDrops::new(context),
        }
    }
}

impl eframe::App for LaunchApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Screen::Editing(app) = &mut self.screen {
            if app.return_to_projects {
                let recents =
                    std::mem::replace(&mut app.recent_projects, RecentProjects::load(None));
                self.control = app.control.take();
                self.screen = show_projects(ctx, recents, None, self.render_state.as_ref());
                #[cfg(target_os = "linux")]
                super::super::assets::invalidate_wayland_file_drops(ctx);
            } else {
                app.logic(ctx, frame);
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let closing = ui.input(|input| input.viewport().close_requested());
        if closing && matches!(self.screen, Screen::Projects(_)) {
            return;
        }
        #[cfg(target_os = "linux")]
        if !closing && let Some(drops) = &mut self.wayland_file_drops {
            drops.capture(ui.ctx());
        }
        match &mut self.screen {
            Screen::Projects(projects) => {
                if let Some(opening) = projects.show(ui, self.render_state.as_ref()) {
                    let recents =
                        std::mem::replace(&mut projects.recents, RecentProjects::load(None));
                    let mut app = open_editor(
                        ui.ctx(),
                        self.render_state.clone(),
                        recents,
                        opening.document,
                        opening.session,
                    );
                    app.control = self.control.take();
                    app.stage_opened_viewport(opening.preview);
                    self.screen = Screen::Editing(Box::new(app));
                    #[cfg(target_os = "linux")]
                    super::super::assets::invalidate_wayland_file_drops(ui.ctx());
                    ui.ctx().request_repaint();
                }
            }
            Screen::Editing(app) => {
                app.ui(ui, frame);
                if app.return_to_projects {
                    ui.ctx().request_repaint();
                }
            }
        }
    }

    fn on_exit(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.wayland_file_drops = None;
        }
        if let Screen::Editing(app) = &mut self.screen {
            app.on_exit();
        }
    }
}

fn show_projects(
    context: &egui::Context,
    recents: RecentProjects,
    startup_path: Option<PathBuf>,
    render_state: Option<&egui_wgpu::RenderState>,
) -> Screen {
    theme::configure(context, theme::Palette::default());
    context.memory_mut(|memory| {
        if let Some(focused) = memory.focused() {
            memory.surrender_focus(focused);
        }
    });
    context.send_viewport_cmd(egui::ViewportCommand::Title("Zeph3D Projects".into()));
    let mut projects = Projects::new(recents);
    if let Some(path) = startup_path {
        projects.path = path.display().to_string();
        projects.start_open(context, path, false, render_state);
    }
    Screen::Projects(Box::new(projects))
}

fn open_editor(
    context: &egui::Context,
    render_state: Option<egui_wgpu::RenderState>,
    recents: RecentProjects,
    document: Document,
    session: EditSession,
) -> EditorApp {
    context.send_viewport_cmd(egui::ViewportCommand::Title("Zeph3D Editor".into()));
    let root = document.root().to_owned();
    EditorApp::new(context, render_state, document, session, &root, recents)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Open,
    New,
}

enum Request {
    Open(PathBuf),
    OpenRecent(PathBuf),
    Create,
}

struct Projects {
    recents: RecentProjects,
    details: Vec<RecentDetails>,
    query: String,
    form: Form,
    path: String,
    draft: NewProject,
    error: Option<String>,
    loading: Option<ProjectLoad>,
    help: Help,
}

struct RecentDetails {
    missing: bool,
    repository: Option<String>,
}

impl Projects {
    fn new(recents: RecentProjects) -> Self {
        let details = Self::recent_details(&recents);
        let draft = NewProject::in_parent(recents.new_project_parent());
        Self {
            recents,
            details,
            query: String::new(),
            form: Form::Open,
            path: String::new(),
            draft,
            error: None,
            loading: None,
            help: Help::default(),
        }
    }

    fn recent_details(recents: &RecentProjects) -> Vec<RecentDetails> {
        recents
            .projects()
            .iter()
            .map(|project| RecentDetails {
                missing: project.is_missing(),
                repository: super::git::repository_label(project.root()),
            })
            .collect()
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        render_state: Option<&egui_wgpu::RenderState>,
    ) -> Option<ProjectOpening> {
        if let Some(loading) = &mut self.loading {
            if let Some(result) = loading.poll(ui.ctx()) {
                self.loading = None;
                match result {
                    Ok(opening) => return Some(opening),
                    Err(error) => {
                        self.error = Some(format!("Open project: {error:#}"));
                        self.form = Form::Open;
                    }
                }
            } else {
                loading.show(ui);
                return None;
            }
        }
        if Help::shortcut(ui) {
            self.help.open(ui.ctx());
        }
        if !self.help.is_open()
            && let Some(path) = take_project_drop(ui.ctx())
        {
            self.path = path.display().to_string();
            self.form = Form::Open;
            self.start_open(ui.ctx(), path, false, render_state);
            return None;
        }
        let request = egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(egui::Margin::symmetric(36, 28)),
            )
            .show(ui, |ui| {
                let width = ui.available_width().min(1180.0);
                ui.vertical_centered(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(width);
                            self.show_content(ui)
                        },
                    )
                    .inner
                })
                .inner
            })
            .inner;
        if self.help.choose_paper_grove_from_projects(ui.ctx()) {
            self.form = Form::New;
            self.draft.choose_paper_grove();
            self.error = None;
            ui.ctx().request_repaint();
            return None;
        }
        let request = request?;
        match request {
            Request::Open(path) => self.start_open(ui.ctx(), path, false, render_state),
            Request::OpenRecent(path) => {
                self.path = path.display().to_string();
                self.start_open(ui.ctx(), path, true, render_state);
            }
            Request::Create => match self.create_project() {
                Ok(opening) => return Some(opening.into()),
                Err(error) => self.error = Some(format!("Create project: {error:#}")),
            },
        }
        ui.ctx().request_repaint();
        None
    }

    fn create_project(&mut self) -> anyhow::Result<(Document, EditSession)> {
        let opening = self.draft.create()?;
        self.recents.record_creation(&opening.0);
        Ok(opening)
    }

    fn start_open(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        recent: bool,
        render_state: Option<&egui_wgpu::RenderState>,
    ) {
        self.error = None;
        match ProjectLoad::start(ctx, path, recent, render_state) {
            Ok(loading) => self.loading = Some(loading),
            Err(error) => {
                self.form = Form::Open;
                self.error = Some(format!("Open project: {error:#}"));
            }
        }
    }

    fn show_content(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Zeph3D")
                    .size(17.0)
                    .color(theme::accent(ui)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.hyperlink_to("GitHub", GITHUB_URL);
                ui.hyperlink_to("Documentation", DOCUMENTATION_URL);
            });
        });
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Projects").size(38.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.form_button(ui, Form::New, "New project");
                self.form_button(ui, Form::Open, "Open project");
                if ui
                    .button("Find a workflow")
                    .on_hover_text("Help (F1)")
                    .clicked()
                {
                    self.help.open(ui.ctx());
                }
            });
        });
        ui.add_space(13.0);
        ui.separator();
        ui.add_space(18.0);
        let gap = 22.0;
        let columns = ui.available_width() - gap;
        let recent_width = (columns * 0.62).floor();
        let form_width = columns - recent_width;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let recent = ui
                .vertical(|ui| {
                    ui.set_width(recent_width);
                    self.recent_projects(ui)
                })
                .inner;
            ui.vertical(|ui| {
                ui.set_width(form_width);
                self.project_form(ui).or(recent)
            })
            .inner
        })
        .inner
    }

    fn form_button(&mut self, ui: &mut egui::Ui, form: Form, label: &str) {
        if ui
            .add_sized(
                [108.0, 34.0],
                egui::Button::new(label).selected(self.form == form),
            )
            .clicked()
        {
            self.form = form;
            self.error = None;
        }
    }

    fn project_form(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        let width = ui.available_width() - 36.0;
        egui::Frame::new()
            .fill(theme::chrome(ui))
            .corner_radius(10)
            .inner_margin(18)
            .show(ui, |ui| {
                ui.set_width(width);
                let action = match self.form {
                    Form::Open => self.open_project(ui),
                    Form::New => {
                        ui.label(egui::RichText::new("Create a project").size(20.0).strong());
                        ui.add_space(10.0);
                        let submit = self.draft.fields(ui, &mut self.error);
                        ui.add_space(12.0);
                        let ready = self.draft.ready();
                        let create = ui.add_enabled(
                            ready,
                            egui::Button::new("Create project").min_size(egui::vec2(116.0, 30.0)),
                        );
                        (ready && (create.clicked() || submit)).then_some(Request::Create)
                    }
                };
                if let Some(error) = &self.error {
                    ui.add_space(8.0);
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                action
            })
            .inner
    }

    fn open_project(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        ui.label(egui::RichText::new("Open a project").size(20.0).strong());
        ui.add_space(10.0);
        let label = ui.label("Project file or folder");
        let path = ui
            .add(
                egui::TextEdit::singleline(&mut self.path)
                    .desired_width(f32::INFINITY)
                    .hint_text("Path to a .zephproject, .json or project folder"),
            )
            .labelled_by(label.id);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    path_from_field(&self.path).is_some(),
                    egui::Button::new("Open").min_size(egui::vec2(72.0, 30.0)),
                )
                .clicked()
                || (path.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            {
                return path_from_field(&self.path).map(|path| Request::Open(path.to_owned()));
            }
            #[cfg(windows)]
            if ui
                .add(egui::Button::new("Browse…").min_size(egui::vec2(80.0, 30.0)))
                .clicked()
            {
                match crate::platform::browse_project() {
                    Ok(Some(path)) => {
                        self.path = path.display().to_string();
                        return Some(Request::Open(path));
                    }
                    Ok(None) => {}
                    Err(error) => self.error = Some(format!("{error:#}")),
                }
            }
            None
        })
        .inner
    }

    fn recent_projects(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Recent projects").size(20.0).strong());
            if self.details.iter().any(|entry| entry.missing) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Remove missing").clicked() {
                        self.recents.remove_missing();
                        self.details = Self::recent_details(&self.recents);
                    }
                });
            }
        });
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .desired_width(f32::INFINITY)
                .hint_text("Search by name or path"),
        );
        if let Some(warning) = self.recents.warning() {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
        ui.add_space(8.0);
        let query = self.query.to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("recent-projects")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let row_width = ui.available_width();
                let mut found = false;
                let mut request = None;
                for (project, details) in self.recents.projects().iter().zip(&self.details) {
                    if !search_matches(project, &query) {
                        continue;
                    }
                    found = true;
                    let open = ui
                        .push_id(&project.path, |ui| details.show_row(ui, project, row_width))
                        .inner;
                    if open {
                        request = Some(Request::OpenRecent(project.path.clone()));
                    }
                    ui.add_space(6.0);
                }
                if !found {
                    ui.weak(if self.recents.projects().is_empty() {
                        "Opened projects will appear here."
                    } else {
                        "No projects match your search."
                    });
                }
                request
            })
            .inner
    }
}

impl RecentDetails {
    fn show_row(&self, ui: &mut egui::Ui, project: &RecentProject, row_width: f32) -> bool {
        let width = row_width - 102.0;
        egui::Frame::new()
            .fill(theme::chrome(ui))
            .corner_radius(7)
            .inner_margin(egui::Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.add(
                            egui::Label::new(egui::RichText::new(&project.title).strong())
                                .truncate(),
                        )
                        .on_hover_text(&project.title);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(project.path.display().to_string()).weak(),
                            )
                            .truncate(),
                        )
                        .on_hover_text(project.path.display().to_string());
                        if let Some(repository) = &self.repository {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(repository)
                                        .small()
                                        .color(theme::accent(ui)),
                                )
                                .truncate(),
                            );
                        }
                    });
                    if self.missing {
                        ui.colored_label(ui.visuals().warn_fg_color, "Missing");
                        false
                    } else {
                        ui.add(egui::Button::new("Open").min_size(egui::vec2(66.0, 28.0)))
                            .clicked()
                    }
                })
                .inner
            })
            .inner
    }
}

fn search_matches(project: &RecentProject, query: &str) -> bool {
    let title = project.title.to_lowercase();
    let path = project.path.to_string_lossy().to_lowercase();
    query
        .split_whitespace()
        .all(|word| title.contains(word) || path.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_grove_workflow_preserves_the_projects_form_until_create() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp
            .path()
            .join("A chosen folder with several words that exceed the project form width");
        let mut launcher = Projects::new(RecentProjects::load(Some(temp.path().join("state"))));
        launcher.draft = NewProject::test_draft("Custom title", &folder);
        let ctx = egui::Context::default();
        let frame = |launcher: &mut Projects, events| {
            let mut opening = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(880.0, 610.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| opening = launcher.show(ui, None),
            );
            (opening, output)
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut launcher, vec![key(egui::Key::F1)]);
        frame(&mut launcher, vec![]);
        frame(&mut launcher, vec![egui::Event::Text("paper grove".into())]);
        frame(&mut launcher, vec![key(egui::Key::Enter)]);
        let (opening, output) = frame(&mut launcher, vec![]);
        assert!(launcher.form == Form::New && !launcher.help.is_open());
        assert!(opening.is_none() && !folder.exists());
        let pos = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "Create project" => {
                    let center = text.visual_bounding_rect().center();
                    clipped.clip_rect.contains(center).then_some(center)
                }
                _ => None,
            })
            .expect("visible Create project button");
        assert!(ctx.content_rect().contains(pos));
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut launcher,
            vec![egui::Event::PointerMoved(pos), click(true)],
        );
        let opened = frame(&mut launcher, vec![click(false)])
            .0
            .expect("created project");
        assert_eq!(opened.document.root(), folder);
        assert_eq!(opened.session.project().title, "Custom title");
        assert_eq!(opened.session.inspect().default_scene, "trail");
        Ok(())
    }

    #[test]
    fn project_creation_submits_once_from_the_focused_name() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let mut launcher = Projects::new(RecentProjects::load(None));
        launcher.form = Form::New;
        launcher.draft = NewProject::in_parent(Some(temp.path().to_owned()));
        let ctx = egui::Context::default();
        let frame = |launcher: &mut Projects, events| {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 650.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| action = launcher.project_form(ui),
            );
            (action, output)
        };
        let (_, output) = frame(&mut launcher, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "My Project" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("editable default project name");
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &mut launcher,
            vec![egui::Event::PointerMoved(pos), click(true)],
        );
        frame(&mut launcher, vec![click(false)]);
        let enter = |repeat| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(matches!(
            frame(&mut launcher, vec![enter(false)]).0,
            Some(Request::Create)
        ));
        let (document, session) = launcher.create_project()?;
        assert_eq!(document.root(), temp.path().join("My Project"));
        assert_eq!(session.project().title, "My Project");
        assert!(!document.root().join(".git").exists());
        assert!(frame(&mut launcher, vec![enter(true)]).0.is_none());
        Ok(())
    }

    #[test]
    fn launcher_remembers_the_parent_of_successful_project_creation_only() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let state = directory.path().join("state");
        let mut launcher = Projects::new(RecentProjects::load(Some(state.clone())));
        let target = directory.path().join("Games/Example");
        launcher.draft = NewProject::test_draft("Example", &target);
        let (created, _) = launcher.create_project()?;
        assert_eq!(created.root(), target);

        let different_parent = directory.path().join("Elsewhere");
        let opened_root = different_parent.join("Opened");
        let (opened, session) = NewProject::test_draft("Opened", &opened_root).create()?;
        launcher.recents.record(&opened, &session.project().title);
        launcher.draft = NewProject::test_draft("Already occupied", &opened_root);
        assert!(launcher.create_project().is_err());
        assert_eq!(
            RecentProjects::load(Some(state))
                .new_project_parent()
                .as_deref(),
            target.parent()
        );
        Ok(())
    }
}
