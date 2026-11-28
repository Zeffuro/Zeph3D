use std::{
    env,
    fs::File,
    io::{self, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use zeph_render::{
    SceneDocuments,
    editing::{ComponentMigration, EditCommand, EditSession},
    is_project_descriptor,
};

const HELP: &str = "Usage:\n  zeph-edit inspect <project-dir-or-manifest> [scene-id]\n  zeph-edit apply <project-dir-or-manifest> <commands.json> [--output <manifest>]\n  zeph-edit migrate-components <project-dir-or-manifest> [--output <manifest.json>]\n  zeph-edit split-scenes <project-dir-or-manifest> --output <manifest>\n\nCommands are a JSON array, for example:\n  [{\"command\":\"set_scene_title\",\"scene\":\"cube\",\"title\":\"Preview\"}, {\"command\":\"undo\"}]\n\nWithout --output, apply prints the resulting project summary. --output creates a new manifest file. Use .zephproject for a split project descriptor.";

fn main() -> Result<()> {
    zeph_showcase_game::register()?;
    let mut args = env::args_os().skip(1);
    let action = args.next().context(HELP)?;
    if action == "--help" || action == "-h" {
        println!("{HELP}");
        return Ok(());
    }
    let root = PathBuf::from(args.next().context(HELP)?);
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
        Some("apply") => {
            let commands = PathBuf::from(args.next().context(HELP)?);
            let output = match args.next() {
                Some(flag) if flag == "--output" => Some(PathBuf::from(args.next().context(HELP)?)),
                None => None,
                _ => bail!("{HELP}"),
            };
            ensure!(args.next().is_none(), "{HELP}");
            let file = File::open(&commands)
                .with_context(|| format!("open commands {}", commands.display()))?;
            let commands: Vec<EditCommand> = serde_json::from_reader(BufReader::new(file))
                .with_context(|| format!("parse commands {}", commands.display()))?;
            let mut session = load_project(&root)?;
            for (index, command) in commands.into_iter().enumerate() {
                session
                    .execute(command)
                    .with_context(|| format!("command {}", index + 1))?;
            }
            if let Some(output) = output {
                session.validate_runtime_ui_sources(
                    output
                        .parent()
                        .filter(|parent| !parent.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new(".")),
                )?;
                let independent = SceneDocuments::default();
                let prepared = session.prepare_manifest(
                    parent(&output),
                    is_project_descriptor(&output).then_some(&independent),
                )?;
                install_manifest(&output, prepared.bytes())?;
                prepared.commit();
            } else {
                serde_json::to_writer_pretty(&mut stdout, &session.inspect())?;
                writeln!(stdout)?;
            }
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
                    install_manifest(&path, bytes)?;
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
            install_manifest(&output, prepared.bytes())?;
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

fn install_manifest(path: &Path, manifest: &[u8]) -> Result<()> {
    let parent = parent(path);
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("create temporary manifest in {}", parent.display()))?;
    file.write_all(manifest)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .with_context(|| format!("install manifest {}", path.display()))?;
    Ok(())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
