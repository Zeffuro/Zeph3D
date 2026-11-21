use std::{
    env,
    fs::File,
    io::{self, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use zeph_render::editing::{EditCommand, EditSession};

const HELP: &str = "Usage:\n  zeph-edit inspect <project-dir> [scene-id]\n  zeph-edit apply <project-dir> <commands.json> [--output <manifest.json>]\n\nCommands are a JSON array, for example:\n  [{\"command\":\"set_scene_title\",\"scene\":\"cube\",\"title\":\"Preview\"}, {\"command\":\"undo\"}]\n\nWithout --output, apply prints the resulting project summary. --output creates a new manifest file.";

fn main() -> Result<()> {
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
            let session = EditSession::load(&root)?;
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
            let mut session = EditSession::load(&root)?;
            for (index, command) in commands.into_iter().enumerate() {
                session
                    .execute(command)
                    .with_context(|| format!("command {}", index + 1))?;
            }
            if let Some(output) = output {
                install_manifest(&output, &session.manifest_json()?)?;
            } else {
                serde_json::to_writer_pretty(&mut stdout, &session.inspect())?;
                writeln!(stdout)?;
            }
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
}

fn install_manifest(path: &Path, manifest: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("create temporary manifest in {}", parent.display()))?;
    file.write_all(manifest)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .with_context(|| format!("install manifest {}", path.display()))?;
    Ok(())
}
