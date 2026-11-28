use std::{
    ffi::OsString,
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{Asset, AssetKind, EnvironmentMap, FontAsset, Mesh, SkinAsset, Texture};

use super::{ChangedFile, Git, PatchKind, git_path, is_id};

const ASSET_CAP: usize = 16 * 1024 * 1024;

pub(in crate::editor::workspace) struct AssetChange {
    pub before: AssetVersion,
    pub after: AssetVersion,
}

pub(in crate::editor::workspace) enum AssetVersion {
    Absent,
    Summary(Vec<(&'static str, String)>),
    Unavailable(String),
}

pub(super) fn compare(
    git: &Git<'_>,
    root: &Path,
    commit: Option<&str>,
    file: &ChangedFile,
    kind: PatchKind,
) -> Option<AssetChange> {
    let path = git_path(&file.path).ok()?;
    let from = if kind == PatchKind::Commit
        || matches!(
            file.status()
                .as_bytes()
                .get(usize::from(kind == PatchKind::Unstaged)),
            Some(b'R' | b'C')
        ) {
        file.previous_path
            .as_deref()
            .and_then(|path| git_path(path).ok())
    } else {
        None
    };
    let from = from.as_deref().unwrap_or(&path);
    let cooked = |path: &std::ffi::OsStr| {
        Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zasset"))
    };
    if !cooked(&path) && !cooked(from) {
        return None;
    }

    let (before, after) = match kind {
        PatchKind::Commit => {
            let id = commit?;
            (blob(git, &format!("{id}^1"), from), blob(git, id, &path))
        }
        PatchKind::Staged => (blob(git, "HEAD", from), blob(git, "", &path)),
        PatchKind::Unstaged => (blob(git, "", from), working(root, Path::new(&path))),
        PatchKind::Untracked => (Ok(AssetVersion::Absent), working(root, Path::new(&path))),
    };
    let describe_error = |error: anyhow::Error| AssetVersion::Unavailable(format!("{error:#}"));
    Some(AssetChange {
        before: before.unwrap_or_else(describe_error),
        after: after.unwrap_or_else(describe_error),
    })
}

fn blob(git: &Git<'_>, revision: &str, path: &std::ffi::OsStr) -> Result<AssetVersion> {
    let mut expression = OsString::from(format!("{revision}:"));
    expression.push(path);
    let output = git.run(
        git.query()
            .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
            .arg(expression),
        128,
        &[0, 1],
    )?;
    if output.code == Some(1) {
        return Ok(AssetVersion::Absent);
    }
    let id = std::str::from_utf8(&output.bytes)?.trim();
    ensure!(is_id(id) && !output.truncated, "Invalid Git blob ID");
    let bytes = git.read(&["cat-file", "-s", id], 128, &[0])?;
    let bytes: u64 = std::str::from_utf8(&bytes.bytes)?.trim().parse()?;
    describe(bytes, || {
        let output = git.read(&["cat-file", "blob", id], ASSET_CAP, &[0])?;
        ensure!(!output.truncated, "Asset preview exceeds its size limit");
        Ok(output.bytes)
    })
}

fn working(root: &Path, path: &Path) -> Result<AssetVersion> {
    let candidate = root.join(path);
    let info = match candidate.symlink_metadata() {
        Ok(info) => info,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(AssetVersion::Absent),
        Err(error) => return Err(error).context("Inspect working asset"),
    };
    let resolved = candidate.canonicalize()?;
    ensure!(
        info.is_file() && resolved.starts_with(root),
        "Asset preview requires a regular file inside the project"
    );
    describe(info.len(), || {
        let mut bytes = Vec::new();
        fs::File::open(&resolved)?
            .take(ASSET_CAP as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn describe(bytes: u64, read: impl FnOnce() -> Result<Vec<u8>>) -> Result<AssetVersion> {
    let mut rows = vec![("Size", format!("{bytes} bytes"))];
    if bytes > ASSET_CAP as u64 {
        rows.push(("Details", "Asset preview limited to 16 MiB".to_owned()));
        return Ok(AssetVersion::Summary(rows));
    }
    let raw = read()?;
    ensure!(raw.len() as u64 == bytes, "Asset changed while reading");
    let asset = Asset::decode(&raw).context("Read cooked asset metadata")?;
    let kind = match asset.kind {
        AssetKind::Texture => "Texture",
        AssetKind::Mesh => "Mesh",
        AssetKind::Animation => "Skinned animation",
        AssetKind::Environment => "HDR environment",
        AssetKind::Font => "Font",
    };
    rows.splice(
        0..0,
        [
            ("Type", kind.to_owned()),
            ("Asset ID", asset.id.to_string()),
            ("Schema", asset.schema_version.to_string()),
        ],
    );
    match asset.kind {
        AssetKind::Texture => {
            let texture = Texture::decode(&asset)?;
            let [width, height] = texture.dimensions();
            rows.push(("Dimensions", format!("{width} × {height}")));
            rows.push((
                "Color space",
                if texture.srgb() { "sRGB" } else { "Linear" }.to_owned(),
            ));
        }
        AssetKind::Mesh => {
            let mesh = Mesh::decode(&asset)?;
            let primitives = mesh.primitives();
            let triangles = primitives
                .iter()
                .map(|primitive| primitive.indices.len() / 3)
                .sum::<usize>();
            rows.push(("Primitives", primitives.len().to_string()));
            rows.push(("Triangles", triangles.to_string()));
        }
        AssetKind::Animation => {
            let animation = SkinAsset::decode(&asset)?;
            rows.push(("Clips", animation.clips().len().to_string()));
            rows.push(("Joints", animation.joints().len().to_string()));
        }
        AssetKind::Environment => {
            let environment = EnvironmentMap::decode(&asset)?;
            let [width, height] = environment.dimensions();
            rows.push(("Dimensions", format!("{width} × {height}")));
            rows.push(("Mip levels", environment.mips().len().to_string()));
        }
        AssetKind::Font => {
            let [width, height] = FontAsset::decode(&asset)?.atlas.dimensions();
            rows.push(("Atlas", format!("{width} × {height}")));
        }
    }
    rows.push(("Dependencies", asset.dependencies.len().to_string()));
    rows.push((
        "Content hash",
        blake3::Hash::from_bytes(asset.hash).to_hex()[..12].to_owned(),
    ));
    Ok(AssetVersion::Summary(rows))
}
