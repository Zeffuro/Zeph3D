use std::{collections::HashMap, path::PathBuf};

use zeph_asset::AssetId;
use zeph_ui::{Layer, WidgetId};

use crate::editor::{Editor, script_editor::ScriptFile, ui_authoring::widget_kind};

pub(super) const RESULT_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Category {
    Scenes,
    Entities,
    Widgets,
    Assets,
    Scripts,
    Actions,
}

impl Category {
    pub(super) const ALL: [Self; 6] = [
        Self::Scenes,
        Self::Entities,
        Self::Widgets,
        Self::Assets,
        Self::Scripts,
        Self::Actions,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Scenes => "Scenes",
            Self::Entities => "Entities",
            Self::Widgets => "UI widgets",
            Self::Assets => "Assets",
            Self::Scripts => "Scripts",
            Self::Actions => "Actions",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Scene(String),
    Entity {
        scene: String,
        entity: String,
    },
    Widget {
        scene: String,
        document: AssetId,
        widget: WidgetId,
        layer: Layer,
    },
    Asset(PathBuf),
    Script(ScriptFile),
    Action(String),
}

impl Target {
    fn category(&self) -> Category {
        match self {
            Self::Scene(_) => Category::Scenes,
            Self::Entity { .. } => Category::Entities,
            Self::Widget { .. } => Category::Widgets,
            Self::Asset(_) => Category::Assets,
            Self::Script(_) => Category::Scripts,
            Self::Action(_) => Category::Actions,
        }
    }
}

#[derive(Clone)]
pub(super) struct ResultRow {
    pub(super) title: String,
    pub(super) context: String,
    pub(super) category: Category,
    pub(super) target: Target,
    pub(super) unavailable: Option<String>,
    search_title: String,
    search_context: String,
}

impl ResultRow {
    fn new(title: impl Into<String>, context: String, target: Target) -> Self {
        let title = title.into();
        let search_title = normalized(&title);
        let mut search_context = normalized(&context);
        if let Target::Action(id) = &target {
            search_context.push(' ');
            search_context.push_str(id);
        }
        Self {
            title,
            context,
            category: target.category(),
            target,
            unavailable: None,
            search_title,
            search_context,
        }
    }

    fn rank(&self, query: &str, terms: &[&str]) -> Option<u8> {
        let title = &self.search_title;
        if query.is_empty() || title == query {
            Some(0)
        } else if title.starts_with(query) {
            Some(1)
        } else if title.contains(query) {
            Some(2)
        } else if terms.iter().all(|term| title.contains(term)) {
            Some(3)
        } else if terms
            .iter()
            .all(|term| title.contains(term) || self.search_context.contains(term))
        {
            Some(4)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    rows: Vec<ResultRow>,
}

impl Catalog {
    pub(super) fn snapshot(editor: &Editor) -> Self {
        let project = editor.session.project();
        let mut rows = Vec::new();
        for scene in &project.scenes {
            let path = match &scene.editor_folder {
                Some(folder) if !folder.is_empty() => format!("{folder}/{}", scene.id),
                _ => scene.id.clone(),
            };
            let scene_context = format!("{} / {path}", scene.title);
            rows.push(ResultRow::new(
                &scene.title,
                path,
                Target::Scene(scene.id.clone()),
            ));

            if let Some(entities) = scene.entities() {
                let names: HashMap<_, _> = entities
                    .entities
                    .iter()
                    .map(|entity| (entity.id.as_str(), entity.name.as_str()))
                    .collect();
                for entity in &entities.entities {
                    let parent = entity
                        .parent
                        .as_deref()
                        .and_then(|id| names.get(id).copied());
                    let context = match parent {
                        Some(parent) => format!("{scene_context} / {parent} / {}", entity.id),
                        None => format!("{scene_context} / {}", entity.id),
                    };
                    rows.push(ResultRow::new(
                        &entity.name,
                        context,
                        Target::Entity {
                            scene: scene.id.clone(),
                            entity: entity.id.clone(),
                        },
                    ));
                }
            }

            if let Some(id) = scene.runtime_ui_id()
                && let Some(document) = project.runtime_ui(id)
            {
                let _ = document.visit_widgets(|node, layer| {
                    let kind = widget_kind(node);
                    let title = match node.text.trim() {
                        "" => kind,
                        caption => caption,
                    };
                    let context = format!(
                        "{scene_context} / {id} / {} / {kind} #{}",
                        layer.as_str(),
                        node.id,
                    );
                    rows.push(ResultRow::new(
                        title,
                        context,
                        Target::Widget {
                            scene: scene.id.clone(),
                            document: id.clone(),
                            widget: node.id,
                            layer,
                        },
                    ));
                });
            }
        }

        for (path, id, kind) in editor.assets.project_search_assets() {
            let path_text = path.to_string_lossy().replace('\\', "/");
            let title = path_text.rsplit('/').next().unwrap_or(&path_text);
            let context = match id {
                Some(id) => format!("{} / {path_text} / {id}", kind.label()),
                None => format!("{} / {path_text}", kind.label()),
            };
            rows.push(ResultRow::new(
                title,
                context,
                Target::Asset(path.to_owned()),
            ));
        }

        for (file, path) in editor.script_editor.project_search_scripts() {
            let filename = path.rsplit('/').next().unwrap_or(path);
            let id = &file.id;
            let (language, title) = if let Some(crate_name) = id.as_str().strip_prefix("plugin/") {
                (
                    "Rust",
                    if file.module.is_some() {
                        filename
                    } else {
                        crate_name
                    },
                )
            } else if id.as_str().starts_with("shader/") {
                ("WGSL", filename)
            } else {
                ("Luau", filename)
            };
            rows.push(ResultRow::new(
                title,
                format!("{language} / {path} / {id}"),
                Target::Script(file.clone()),
            ));
        }

        for (id, label, group, unavailable) in editor.project_search_actions() {
            let mut row = ResultRow::new(label, group.to_owned(), Target::Action(id.to_owned()));
            row.unavailable = unavailable.map(str::to_owned);
            rows.push(row);
        }

        Self { rows }
    }

    pub(super) fn matches(&self, query: &str, category: Option<Category>) -> Vec<&ResultRow> {
        let query = normalized(query);
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut matches: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| category.is_none_or(|category| row.category == category))
            .filter_map(|(index, row)| row.rank(&query, &terms).map(|rank| (rank, row, index)))
            .collect();
        let order = |a: &(u8, &ResultRow, usize), b: &(u8, &ResultRow, usize)| {
            (a.0, a.1.category, &a.1.search_title, &a.1.context, a.2).cmp(&(
                b.0,
                b.1.category,
                &b.1.search_title,
                &b.1.context,
                b.2,
            ))
        };
        if matches.len() > RESULT_LIMIT {
            matches.select_nth_unstable_by(RESULT_LIMIT, order);
            matches.truncate(RESULT_LIMIT);
        }
        matches.sort_unstable_by(order);
        matches.into_iter().map(|(_, row, _)| row).collect()
    }
}

fn normalized(text: &str) -> String {
    text.trim().replace('\\', "/").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_search_ranks_titles_and_disambiguates_duplicate_names() {
        let entity = |title, scene: &str, context: &str| {
            ResultRow::new(
                title,
                context.to_owned(),
                Target::Entity {
                    scene: scene.to_owned(),
                    entity: "switch".to_owned(),
                },
            )
        };
        let catalog = Catalog {
            rows: vec![
                entity("Lever", "workshop", "Workshop / controls/switch"),
                entity("Switch Stand", "workshop", "Workshop / controls/stand"),
                entity("Switch", "workshop", "Workshop / controls/switch"),
                entity("Switch", "lobby", "Lobby / props/switch"),
                ResultRow::new(
                    "Switch",
                    "Mesh / assets/mesh/switch.zasset".to_owned(),
                    Target::Asset(PathBuf::from("assets/mesh/switch.zasset")),
                ),
            ],
        };

        let rows = catalog.matches("sWiTcH", Some(Category::Entities));
        assert_eq!(
            rows.iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Switch", "Switch", "Switch Stand", "Lever"]
        );
        assert_eq!(rows[0].context, "Lobby / props/switch");
        assert_eq!(rows[1].context, "Workshop / controls/switch");

        let rows = catalog.matches("lobby switch", None);
        assert!(matches!(
            rows.as_slice(),
            [row] if matches!(&row.target, Target::Entity { scene, entity }
                if scene == "lobby" && entity == "switch")
        ));
        assert_eq!(catalog.matches(r"assets\mesh", None).len(), 1);
    }

    #[test]
    fn project_search_preserves_best_matches_at_the_result_limit() {
        let mut rows: Vec<_> = (0..=RESULT_LIMIT)
            .rev()
            .map(|i| {
                let title = format!("Scene common {i:03}");
                ResultRow::new(&title, String::new(), Target::Scene(title.clone()))
            })
            .collect();
        rows.push(ResultRow::new(
            "Common",
            String::new(),
            Target::Action("common".to_owned()),
        ));

        let catalog = Catalog { rows };
        let results = catalog.matches("common", None);
        assert_eq!(results.len(), RESULT_LIMIT);
        assert_eq!(results[0].title, "Common");
        assert_eq!(results[1].title, "Scene common 000");
    }
}
