use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, RUNTIME_LOCATIONS_FILE, RuntimeAssetDir};

use super::{
    import::prepare_parent,
    index::Stamp,
    jobs::check_regular,
    relocation::{check_stamp, runtime_name},
};

pub(super) fn install(
    root: &Path,
    id: &AssetId,
    source: &Path,
    destination: &Path,
    stamp: Stamp,
) -> Result<Option<String>> {
    let assets = root.join("assets");
    let _lock = lock_runtime_locations(&assets)?;
    let mut locations = RuntimeAssetDir::open(&assets)?;
    ensure!(
        locations.require(id)? == source,
        "Runtime file location changed. Refresh the browser."
    );
    check_stamp(source, stamp)?;
    locations.set_path(id, runtime_name(destination)?)?;
    let mut metadata = tempfile::Builder::new()
        .prefix(".zeph-runtime-locations-")
        .tempfile_in(&assets)?;
    metadata.write_all(&locations.encode()?)?;
    metadata.as_file().sync_all()?;
    prepare_parent(root, destination, true)?;
    let output = root.join(destination);

    // Both names remain usable until the new location is published.
    check_stamp(source, stamp)?;
    fs::hard_link(source, &output).with_context(|| {
        format!(
            "link {} to {} for the move",
            source.display(),
            output.display()
        )
    })?;
    let linked = Stamp::new(&output.symlink_metadata()?);
    if let Err(error) = metadata.persist(assets.join(RUNTIME_LOCATIONS_FILE)) {
        let rollback = unlink(&output, linked);
        return match rollback {
            Ok(()) => Err(error.error).context("publish runtime asset locations"),
            Err(cleanup) => Err(error.error).with_context(|| {
                format!(
                    "publish runtime asset locations. Remove {} manually ({cleanup})",
                    output.display()
                )
            }),
        };
    }
    // Publication is the commit point. If an open handle prevents unlinking, keep both names valid.
    Ok(unlink(source, linked).err().map(|error| {
        format!(
            "The asset was moved, but its old path remains at {} ({error})",
            source.display()
        )
    }))
}

fn unlink(path: &Path, stamp: Stamp) -> Result<()> {
    check_stamp(path, stamp)?;
    Ok(fs::remove_file(path)?)
}

pub(super) fn lock_runtime_locations(assets: &Path) -> Result<File> {
    ensure!(
        assets.symlink_metadata()?.is_dir() && assets.canonicalize()? == assets,
        "Runtime assets must be in the ordinary project assets directory"
    );
    let path = assets.join(".zeph-runtime-locations.lock");
    let open = || OpenOptions::new().read(true).write(true).open(&path);
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            check_regular(&path)?;
            open()?
        }
        Err(error) => return Err(error).context("open runtime asset location lock"),
    };
    file.try_lock()
        .context("Another runtime asset change is in progress")?;
    Ok(file)
}
