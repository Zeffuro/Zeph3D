use std::{
    env,
    fs::File,
    io::{self, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use zeph_render::{
    SceneDocuments,
    editing::{
        ComponentMigration, EditCommand, EditSession, PropertyPatch,
        document::{ProjectDocument, install_copy},
        property_schema,
    },
    is_project_descriptor,
};

mod mcp;

const HELP: &str = r#"Usage:
  zeph-edit inspect <project-dir-or-manifest> [scene-id]
  zeph-edit inspect-properties <project-dir-or-manifest> [scene-id entity-id]
  zeph-edit set-properties <project-dir-or-manifest> <patch.json> [--save | --output <manifest>]
  zeph-edit mcp <project-dir-or-manifest>
  zeph-edit apply <project-dir-or-manifest> <commands.json> [--save | --output <manifest>]
  zeph-edit migrate-components <project-dir-or-manifest> [--output <manifest.json>]
  zeph-edit split-scenes <project-dir-or-manifest> --output <manifest>

Commands are a JSON array, for example:
  [{"command":"set_scene_title","scene":"cube","title":"Preview"}, {"command":"undo"}]

By default, edits are previews. --save updates the opened project after validation.
Entity property inspection reports authored values, resolved animation graphs, and script field access.
--output creates a new manifest file. Use .zephproject for a split project descriptor."#;

fn main() -> Result<()> {
    zeph_showcase_game::register()?;
    let mut args = env::args_os().skip(1);
    let action = args.next().context(HELP)?;
    if action == "--help" || action == "-h" {
        println!("{HELP}");
        return Ok(());
    }
    let root = PathBuf::from(args.next().context(HELP)?);
    if action == "mcp" {
        ensure!(args.next().is_none(), "{HELP}");
        return mcp::serve(&root);
    }
    let mut stdout = io::stdout().lock();
    match action.to_str() {
        Some("inspect") => {
            let id = args.next();
            ensure!(args.next().is_none(), "{HELP}");
            let session = load_project(&root)?;
            if let Some(id) = id {
                let id = id.to_str().context("scene ID must be UTF-8")?;
                serde_json::to_writer_pretty(&mut stdout, &session.inspect_scene(id)?)?;
            } else {
                serde_json::to_writer_pretty(&mut stdout, &session.inspect())?;
            }
            writeln!(stdout)?;
        }
        Some("inspect-properties") => {
            let scene = args.next();
            let entity = args.next();
            ensure!(args.next().is_none(), "{HELP}");
            let session = load_project(&root)?;
            let properties = match (scene, entity) {
                (Some(scene), Some(entity)) => session.inspect_entity_properties(
                    scene.to_str().context("scene ID must be UTF-8")?,
                    entity.to_str().context("entity ID must be UTF-8")?,
                )?,
                (None, None) => property_schema(),
                _ => bail!("{HELP}"),
            };
            serde_json::to_writer_pretty(&mut stdout, &properties)?;
            writeln!(stdout)?;
        }
        Some("set-properties") => {
            let input = PathBuf::from(args.next().context(HELP)?);
            let destination = EditDestination::parse(args)?;
            let file = File::open(&input)
                .with_context(|| format!("open property patch {}", input.display()))?;
            let patch: PropertyPatch = serde_json::from_reader(BufReader::new(file))
                .with_context(|| format!("parse property patch {}", input.display()))?;
            let (mut document, mut session) = ProjectDocument::load(&root)?;
            let result = session.apply_property_patch(patch)?;
            destination.save(&mut document, &mut session)?;
            serde_json::to_writer_pretty(&mut stdout, &result)?;
            writeln!(stdout)?;
        }
        Some("apply") => {
            let commands = PathBuf::from(args.next().context(HELP)?);
            let destination = EditDestination::parse(args)?;
            let file = File::open(&commands)
                .with_context(|| format!("open commands {}", commands.display()))?;
            let commands: Vec<EditCommand> = serde_json::from_reader(BufReader::new(file))
                .with_context(|| format!("parse commands {}", commands.display()))?;
            let (mut document, mut session) = ProjectDocument::load(&root)?;
            for (index, command) in commands.into_iter().enumerate() {
                session
                    .execute(command)
                    .with_context(|| format!("command {}", index + 1))?;
            }
            if matches!(destination, EditDestination::Preview) {
                serde_json::to_writer_pretty(&mut stdout, &session.inspect())?;
                writeln!(stdout)?;
            }
            destination.save(&mut document, &mut session)?;
        }
        Some("migrate-components") => {
            let output = match args.next() {
                Some(flag) if flag == "--output" => Some(PathBuf::from(args.next().context(HELP)?)),
                None => None,
                _ => bail!("{HELP}"),
            };
            ensure!(args.next().is_none(), "{HELP}");
            let session = load_project(&root)?;
            let migration = session.preview_component_migration()?;
            let output = output
                .map(|path| -> Result<_> {
                    let dir = if root.is_file() {
                        root.parent()
                            .filter(|parent| !parent.as_os_str().is_empty())
                            .unwrap_or_else(|| Path::new("."))
                    } else {
                        &root
                    };
                    let path = ComponentMigration::output_path(dir, &path)?;
                    let bytes = migration
                        .manifest()
                        .context("there are no component records to upgrade")?;
                    session.validate_runtime_ui_sources(dir)?;
                    install_copy(&path, bytes)?;
                    Ok(path)
                })
                .transpose()?;
            serde_json::to_writer_pretty(
                &mut stdout,
                &serde_json::json!({"output": output, "steps": migration.steps()}),
            )?;
            writeln!(stdout)?;
        }
        Some("split-scenes") => {
            ensure!(args.next().is_some_and(|flag| flag == "--output"), "{HELP}");
            let output = PathBuf::from(args.next().context(HELP)?);
            ensure!(args.next().is_none(), "{HELP}");
            let output = std::path::absolute(output)?;
            let directory = if root.is_file() {
                parent(&root)
            } else {
                root.as_path()
            };
            let directory = directory
                .canonicalize()
                .context("resolve project directory")?;
            ensure!(
                parent(&output).canonicalize()? == directory,
                "split-scenes output must be in the project directory"
            );
            ensure!(
                is_project_descriptor(&output)
                    || output
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
                "split-scenes output must be a .zephproject or .json file"
            );
            let session = load_project(&root)?;
            let prepared =
                session.prepare_manifest(&directory, Some(&SceneDocuments::default()))?;
            install_copy(&output, prepared.bytes())?;
            prepared.commit();
            writeln!(stdout, "{}", output.display())?;
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}

fn load_project(path: &Path) -> Result<EditSession> {
    if path.is_file() {
        EditSession::load_manifest(path)
    } else {
        EditSession::load(path)
    }
}

enum EditDestination {
    Preview,
    Original,
    Copy(PathBuf),
}

impl EditDestination {
    fn parse(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Self> {
        let destination = match args.next() {
            None => Self::Preview,
            Some(flag) if flag == "--save" => Self::Original,
            Some(flag) if flag == "--output" => Self::Copy(args.next().context(HELP)?.into()),
            _ => bail!("{HELP}"),
        };
        ensure!(args.next().is_none(), "{HELP}");
        Ok(destination)
    }

    fn save(self, document: &mut ProjectDocument, session: &mut EditSession) -> Result<()> {
        match self {
            Self::Preview => Ok(()),
            Self::Original => document.save(session),
            Self::Copy(path) => write_session(session, &path),
        }
    }
}

fn write_session(session: &EditSession, output: &Path) -> Result<()> {
    let root = parent(output);
    session.validate_runtime_ui_sources(root)?;
    let independent = SceneDocuments::default();
    let prepared =
        session.prepare_manifest(root, is_project_descriptor(output).then_some(&independent))?;
    install_copy(output, prepared.bytes())?;
    prepared.commit();
    Ok(())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
