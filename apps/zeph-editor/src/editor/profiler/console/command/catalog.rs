use crate::editor::{Editor, actions, scene_entities};

use super::{matches_entry, split_argument};

pub(super) const SUGGESTION_LIMIT: usize = 8;

#[derive(Clone, Copy)]
pub(super) enum Command {
    Help,
    Clear,
    Scene,
    Scenes,
    Entity,
    Deselect,
    Entities,
    Actions,
    Transform,
    Set,
    Edit,
    Action(&'static str),
}

struct Entry {
    names: &'static [&'static str],
    help: &'static str,
    command: Command,
}

const fn entry(names: &'static [&'static str], help: &'static str, command: Command) -> Entry {
    Entry {
        names,
        help,
        command,
    }
}

const COMMANDS: &[Entry] = &[
    entry(&["help", "?"], "help  Show command syntax", Command::Help),
    entry(
        &["scenes"],
        "scenes [filter]  List project scenes",
        Command::Scenes,
    ),
    entry(&["scene"], "scene <id>  Open a scene", Command::Scene),
    entry(
        &["entities"],
        "entities [filter]  List entities in this scene",
        Command::Entities,
    ),
    entry(
        &["select"],
        "select <id>  Select an entity",
        Command::Entity,
    ),
    entry(
        &["deselect"],
        "deselect  Clear the selection",
        Command::Deselect,
    ),
    entry(
        &["actions"],
        "actions [filter]  Find editor action IDs",
        Command::Actions,
    ),
    entry(
        &["move"],
        "move [@id] <x> <y> <z>  Move by a delta",
        Command::Transform,
    ),
    entry(
        &["rotate"],
        "rotate [@id] <x|y|z> <degrees>  Rotate around the active pivot",
        Command::Transform,
    ),
    entry(
        &["scale"],
        "scale [@id] <factor> or <x> <y> <z>  Scale by a multiplier",
        Command::Transform,
    ),
    entry(
        &["set"],
        "set <property> <value>  Edit the selection",
        Command::Set,
    ),
    entry(
        &["edit"],
        "edit <action-id> {arguments}  Run a typed authoring edit",
        Command::Edit,
    ),
    entry(
        &["play"],
        "play / pause / step / stop  Control Play",
        Command::Action(actions::PLAY_START),
    ),
    entry(&["pause"], "", Command::Action(actions::PLAY_PAUSE)),
    entry(&["step"], "", Command::Action(actions::PLAY_STEP)),
    entry(&["stop"], "", Command::Action(actions::PLAY_STOP)),
    entry(
        &["frame"],
        "frame / undo / redo / save  Run common editor actions",
        Command::Action(actions::FRAME_SELECTION),
    ),
    entry(
        &["clear", "cls"],
        "clear / cls  Clear messages",
        Command::Clear,
    ),
];

pub(super) fn lookup(name: &str) -> Option<Command> {
    COMMANDS
        .iter()
        .find(|entry| entry.names.contains(&name))
        .map(|entry| entry.command)
}

pub(super) fn help() -> impl Iterator<Item = &'static str> {
    COMMANDS
        .iter()
        .map(|entry| entry.help)
        .filter(|help| !help.is_empty())
}

impl Editor {
    pub(super) fn console_suggestions(&self, input: &str) -> Vec<String> {
        let input = input.trim_start();
        let (name, args) = split_argument(input);
        let name = name.to_ascii_lowercase();
        let query = args.to_lowercase();
        let mut results = Vec::new();
        if !input.contains(char::is_whitespace) {
            if name.is_empty() {
                return results;
            }
            for candidate in COMMANDS
                .iter()
                .flat_map(|entry| entry.names.iter().copied())
                .chain(self.editor_action_ids())
                .filter(|candidate| candidate.starts_with(&name))
            {
                add(&mut results, candidate.into());
                if results.len() == SUGGESTION_LIMIT {
                    break;
                }
            }
            return results;
        }
        match lookup(&name) {
            Some(Command::Scene) => complete_ids(
                &mut results,
                "scene ",
                &query,
                self.session
                    .project()
                    .scenes
                    .iter()
                    .map(|scene| (scene.id.as_str(), scene.title.as_str())),
            ),
            Some(Command::Entity | Command::Transform) => {
                let (prefix, query) = if name == "select" {
                    (String::from("select "), query.as_str())
                } else if let Some(target) = query.strip_prefix('@')
                    && !target.contains(char::is_whitespace)
                {
                    (format!("{name} @"), target)
                } else {
                    return results;
                };
                if let Some(scene) = scene_entities(&self.session, &self.selected) {
                    complete_ids(
                        &mut results,
                        &prefix,
                        query,
                        scene
                            .entities
                            .iter()
                            .filter(|entity| !scene.editor_state(&entity.id).locked)
                            .map(|entity| (entity.id.as_str(), entity.name.as_str())),
                    );
                }
            }
            Some(Command::Edit) if !args.contains(char::is_whitespace) && !input.ends_with('}') => {
                for id in self
                    .editor_action_ids()
                    .filter(|id| id.starts_with(&query))
                    .take(SUGGESTION_LIMIT)
                {
                    add(&mut results, format!("edit {id} "));
                }
            }
            Some(Command::Set) if !args.contains(char::is_whitespace) => {
                for property in [
                    "name",
                    "visual",
                    "translation.x",
                    "translation.y",
                    "translation.z",
                    "rotation.x",
                    "rotation.y",
                    "rotation.z",
                    "scale.x",
                    "scale.y",
                    "scale.z",
                ] {
                    if property.starts_with(&query) {
                        add(&mut results, format!("set {property} "));
                    }
                }
                if let Some(scene) = scene_entities(&self.session, &self.selected)
                    && let Some(active) = self.entities.selected()
                    && let Some(entity) = scene.entities.iter().find(|entity| entity.id == active)
                {
                    for component in entity.components.iter() {
                        let Some(schema) = zeph_render::components::descriptor(component.id())
                        else {
                            continue;
                        };
                        for field in schema.fields {
                            let property = format!("{}.{}", component.id(), field.id);
                            if property.starts_with(&query) {
                                add(&mut results, format!("set {property} "));
                            }
                            if results.len() == SUGGESTION_LIMIT {
                                return results;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        results
    }
}

fn complete_ids<'a>(
    results: &mut Vec<String>,
    prefix: &str,
    query: &str,
    entries: impl Iterator<Item = (&'a str, &'a str)> + Clone,
) {
    for (id, _) in entries
        .clone()
        .filter(|(id, _)| id.to_lowercase().starts_with(query))
    {
        add(results, format!("{prefix}{id}"));
        if results.len() == SUGGESTION_LIMIT {
            return;
        }
    }
    for (id, label) in entries {
        if matches_entry(query, id, label) {
            add(results, format!("{prefix}{id}"));
            if results.len() == SUGGESTION_LIMIT {
                return;
            }
        }
    }
}

fn add(results: &mut Vec<String>, candidate: String) {
    if results.len() < SUGGESTION_LIMIT && !results.contains(&candidate) {
        results.push(candidate);
    }
}
