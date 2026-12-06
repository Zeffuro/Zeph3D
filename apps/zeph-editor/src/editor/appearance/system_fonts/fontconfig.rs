use std::{path::PathBuf, process::Command};

use anyhow::{Context, Result, ensure};

use super::{Face, supported};

pub(super) fn enumerate() -> Result<Vec<Face>> {
    let output = Command::new("fc-list")
        .args(["--format", "%{family[0]}\t%{style[0]}\t%{file}\t%{index}\n"])
        .output()
        .context("Open the Fontconfig catalog")?;
    ensure!(
        output.status.success(),
        "Fontconfig returned {}",
        output.status
    );
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let [family, style, path, index] =
                line.split('\t').collect::<Vec<_>>().try_into().ok()?;
            let path = PathBuf::from(path);
            let index = index.parse().ok()?;
            (supported(&path) && index < 65_536).then(|| Face {
                family: family.into(),
                style: style.into(),
                path,
                index,
            })
        })
        .collect())
}
