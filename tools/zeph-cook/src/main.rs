mod animation;
mod environment;
mod font;
mod gltf_color;
mod gltf_image;
mod gltf_material;
mod gltf_mesh;
mod gltf_shared_texture;
mod gltf_skin;
mod gltf_source;
mod gltf_uv;
mod image_source;
mod mesh_import;
mod mesh_texture;
mod preflight;
mod rgba_ktx;
mod texture;
mod ui_font;

use std::{fmt::Write as _, io::Write as _, path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, Dependency, DependencyKind, content_hash};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("zeph-cook: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    const HELP: &str = "Usage:\n  zeph-cook mesh <source.gltf|source.glb> <asset-id> <output.zasset> [--lods] [--shared-textures <assets directory>] [--texture-encoding auto|rgba8|balanced|uastc|etc1s] [--ktx <executable>]\n  zeph-cook texture <source.png|source.jpg|source.jpeg|source.ktx2> <asset-id> <output.zasset> [--linear] [--ktx <executable>]\n  zeph-cook ui-font <bitmap-font.png> <asset-id> <output.zasset> [--ktx <executable>]\n  zeph-cook font <source.ttf|source.otf> <font-id> <output.zasset>\n  zeph-cook anim <source.json|source.gltf|source.glb> <asset-id> <output.zasset>\n  zeph-cook bind-clips <donor.gltf|donor.glb|donor.zasset> <asset-id> <output.zasset> --target <target.zasset>\n  zeph-cook bind-clips <donor.zasset> <asset-id> <output.zasset> --target <target.zasset> --retarget <mapping.json>\n  zeph-cook environment <source.hdr|source.png|source.jpg> <asset-id> <output.zasset>\n\nMesh textures:\n  Auto compresses large block-aligned opaque color maps when KTX is available. Balanced compresses all color maps with UASTC and preserves linear data. UASTC and ETC1S compress all maps. The CLI defaults to RGBA8 unless --ktx is supplied.\n\nTexture options:\n  --linear uses linear instead of sRGB for PNG or JPEG.\n  --ktx (or KTX) selects UASTC encoding for PNG. PNG and JPEG otherwise use built-in RGBA8.";
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.is_none() || command.as_deref().is_some_and(|arg| arg == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let source = PathBuf::from(args.next().context(HELP)?);
    let name = args
        .next()
        .context(HELP)?
        .into_string()
        .ok()
        .context("asset ID must be UTF-8")?;
    let id = AssetId::parse(name)?;
    let output = PathBuf::from(args.next().context(HELP)?);
    ensure!(
        output.extension().is_some_and(|ext| ext == "zasset"),
        "output must end in .zasset"
    );

    let command = command.as_deref().and_then(std::ffi::OsStr::to_str);
    let bytes = match command {
        Some("mesh") => {
            let mut lods = false;
            let mut shared = None;
            let mut encoding = None;
            let mut ktx = None;
            while let Some(flag) = args.next() {
                match flag.to_str() {
                    Some("--lods") if !lods => lods = true,
                    Some("--texture-encoding") if encoding.is_none() => {
                        encoding = Some(args.next().context(HELP)?);
                    }
                    Some("--ktx") if ktx.is_none() => ktx = Some(args.next().context(HELP)?),
                    Some("--shared-textures") if shared.is_none() => {
                        shared = Some(PathBuf::from(args.next().context(HELP)?));
                    }
                    _ => anyhow::bail!("{HELP}"),
                }
            }
            let textures = mesh_import::MeshTextures::new(encoding, ktx)?;
            let cache = std::env::var_os("ZEPH_COOK_SHARED_TEXTURE_CACHE").map(PathBuf::from);
            let shared = shared
                .map(|root| gltf_shared_texture::SharedTextures::open(&root, cache.as_deref()))
                .transpose()?;
            gltf_mesh::cook_internal(&source, &id, lods, shared.as_ref(), &textures)?
        }
        Some("anim") => {
            ensure!(args.next().is_none(), "{HELP}");
            animation::cook(&source, &id)?
        }
        Some("bind-clips") => {
            ensure!(args.next().is_some_and(|flag| flag == "--target"), "{HELP}");
            let target = PathBuf::from(args.next().context(HELP)?);
            if let Some(flag) = args.next() {
                ensure!(flag == "--retarget", "{HELP}");
                let recipe = PathBuf::from(args.next().context(HELP)?);
                ensure!(args.next().is_none(), "{HELP}");
                gltf_skin::retarget_clip(&source, &id, &target, &recipe)?
            } else {
                gltf_skin::bind_clips(&source, &id, &target)?
            }
        }
        Some("environment") => {
            ensure!(args.next().is_none(), "{HELP}");
            environment::cook(&source, &id)?
        }
        Some("font") => {
            ensure!(args.next().is_none(), "{HELP}");
            font::cook(&source, &id)?
        }
        Some(kind @ ("texture" | "ui-font")) => {
            let mut ktx = None;
            let mut linear = false;
            while let Some(flag) = args.next() {
                match flag.to_str() {
                    Some("--ktx") if ktx.is_none() => ktx = Some(args.next().context(HELP)?),
                    Some("--linear") if kind == "texture" && !linear => linear = true,
                    _ => anyhow::bail!("{HELP}"),
                }
            }
            if kind == "texture" {
                texture::cook(&source, &id, ktx.as_deref(), linear)?
            } else {
                ui_font::cook(&source, &id, ktx.as_deref())?
            }
        }
        _ => anyhow::bail!("{HELP}"),
    };
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    if command == Some("bind-clips") {
        temp.persist_noclobber(&output)
    } else {
        temp.persist(&output)
    }
    .with_context(|| format!("install {}", output.display()))?;
    println!(
        "Cooked {id} into {} ({} bytes)",
        output.display(),
        bytes.len()
    );
    Ok(())
}

fn source_dependency(id: &AssetId, bytes: &[u8]) -> Result<Dependency> {
    let mut origin = String::from("source/");
    for byte in content_hash(id.as_str().as_bytes()) {
        write!(&mut origin, "{byte:02x}")?;
    }
    Ok(Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse(origin)?,
        hash: content_hash(bytes),
    })
}
