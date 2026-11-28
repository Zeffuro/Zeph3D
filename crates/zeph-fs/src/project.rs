use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub const PROJECT_MANIFEST: &str = "project.zephproject";
pub const PROJECT_EXTENSION: &str = "zephproject";

pub fn is_project_descriptor(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(PROJECT_EXTENSION))
}

pub fn project_manifest_path(path: &Path) -> PathBuf {
    if !path.is_dir() {
        return path.to_owned();
    }
    let descriptor = path.join(PROJECT_MANIFEST);
    if descriptor
        .symlink_metadata()
        .is_err_and(|error| error.kind() == ErrorKind::NotFound)
    {
        let legacy = path.join("project.json");
        if !legacy
            .symlink_metadata()
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
        {
            return legacy;
        }
    }
    descriptor
}
