use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use object::{Architecture, Object, ObjectKind, read::pe::PeFile64};
use sha2::{Digest, Sha256};

pub const VERSION: &str = "2.14.16";
pub const RELEASE_URL: &str = "https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.16";
pub const ARCHIVE_URL: &str = "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip";
pub const ARCHIVE_BYTES: u64 = 276_016_170;
pub const ARCHIVE_SHA256: &str = "32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b";
pub const FRAMEWORK_TERMS: &str =
    "https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/license.txt";
pub const RTX_TERMS: &str =
    "https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/external/ngx-sdk/license.txt";
pub const REFLEX_TERMS: &str = "https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/external/reflex-sdk-vk/reflex.license.txt";
pub const BRIDGE_NAME: &str = "zeph_streamline.dll";
pub const BRIDGE_ABI: u32 = 3;
const BRIDGE_EXPORT: &[u8] = b"zeph_streamline_abi_v3";
const BRIDGE_SIZE_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) struct FileSpec {
    #[cfg(feature = "setup")]
    pub path: &'static str,
    pub name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

macro_rules! file {
    ($name:literal, $bytes:literal, $sha:literal) => {
        FileSpec {
            #[cfg(feature = "setup")]
            path: concat!("bin/x64/", $name),
            name: $name,
            bytes: $bytes,
            sha256: $sha,
        }
    };
    (root $name:literal, $bytes:literal, $sha:literal) => {
        FileSpec {
            #[cfg(feature = "setup")]
            path: $name,
            name: $name,
            bytes: $bytes,
            sha256: $sha,
        }
    };
}

const COMMON: &[FileSpec] = &[
    file!(
        "sl.interposer.dll",
        652928,
        "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf"
    ),
    file!(
        "sl.common.dll",
        843904,
        "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75"
    ),
    file!(
        "sl.pcl.dll",
        360064,
        "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770"
    ),
    file!(
        "sl.reflex.dll",
        388736,
        "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122"
    ),
    file!(
        "reflex.license.txt",
        20504,
        "ebf83c07fb3b2939908c3795d887afde3161c89a28ba391724efc784ce1bdabe"
    ),
    file!(root "license.txt", 1591, "7b6f23e7d6f3ad6292f9308d2b42cdc3d82ae4e9b2abb55f230279d83bedd43d"),
    file!(root "3rd-party-licenses.md", 14682, "cb251639994465f31d2178c16acedf1ff4f9cef1c370a09782ed36d4c86c1dca"),
];

const SUPER_RESOLUTION: &[FileSpec] = &[
    file!(
        "sl.dlss.dll",
        422016,
        "18871eea87c90345da97d8109faa81ea7d5840e8d99b51b55b0e46cfa177f84e"
    ),
    file!(
        "nvngx_dlss.dll",
        58956912,
        "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e"
    ),
    file!(
        "nvngx_dlss.license.txt",
        26727,
        "3027f23ca5a46dd9cb8183fbd522983a86f64d7daac5982912bf9f214671f294"
    ),
];

const GENERATION: &[FileSpec] = &[
    file!(
        "sl.dlss_g.dll",
        637056,
        "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f"
    ),
    file!(
        "nvngx_dlssg.dll",
        7506544,
        "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7"
    ),
];

pub(crate) fn files(dlss: bool, generation: bool) -> impl Iterator<Item = FileSpec> {
    COMMON
        .iter()
        .copied()
        .chain(
            SUPER_RESOLUTION
                .iter()
                .copied()
                .filter(move |_| dlss || generation),
        )
        .chain(GENERATION.iter().copied().filter(move |_| generation))
}

pub(crate) fn regular(path: &Path) -> Result<File> {
    ensure!(
        path.symlink_metadata()?.file_type().is_file(),
        "{} is not a regular file",
        path.display()
    );
    File::open(path).with_context(|| format!("open {}", path.display()))
}

pub(crate) fn sha256(input: &mut impl Read) -> Result<String> {
    let mut sha = Sha256::new();
    io::copy(input, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

pub fn bridge_abi(path: &Path) -> Result<()> {
    ensure!(
        bridge_exports(path, BRIDGE_EXPORT)?,
        "Zeph bridge ABI mismatch. Install a Zeph3D tool build with bridge ABI {BRIDGE_ABI}"
    );
    Ok(())
}

pub fn bridge_supports_vulkan(path: &Path) -> bool {
    bridge_exports(path, b"zeph_dlss_vk_open").unwrap_or(false)
}

pub fn bridge_supports_dlss_options(path: &Path, vulkan: bool) -> bool {
    let export: &[u8] = if vulkan {
        b"zeph_dlss_vk_configure_v1"
    } else {
        b"zeph_dlss_configure_v1"
    };
    bridge_exports(path, export).unwrap_or(false)
}

fn bridge_exports(path: &Path, name: &[u8]) -> Result<bool> {
    let bridge =
        regular(path).context("Engine bridge missing. Install a matching Zeph3D tool build")?;
    ensure!(
        bridge.metadata()?.len() <= BRIDGE_SIZE_LIMIT,
        "Zeph bridge is too large"
    );
    let mut bytes = Vec::new();
    bridge.take(BRIDGE_SIZE_LIMIT + 1).read_to_end(&mut bytes)?;
    let pe = PeFile64::parse(&*bytes).context("Zeph bridge is not a Windows x64 DLL")?;
    ensure!(
        pe.architecture() == Architecture::X86_64 && pe.kind() == ObjectKind::Dynamic,
        "Zeph bridge is not a Windows x64 DLL"
    );
    Ok(pe.exports()?.iter().any(|export| export.name() == name))
}

pub fn verify_payload(directory: &Path, dlss: bool, generation: bool) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for spec in files(dlss, generation) {
        let path = directory.join(spec.name);
        let mut file = regular(&path)
            .with_context(|| format!("Streamline payload is missing {}", spec.name))?;
        ensure!(
            file.metadata()?.len() == spec.bytes && sha256(&mut file)? == spec.sha256,
            "Streamline file {} failed verification. Reinstall the official {VERSION} runtime",
            spec.name
        );
        paths.push(path);
    }
    let bridge = directory.join(BRIDGE_NAME);
    bridge_abi(&bridge)?;
    paths.push(bridge);
    Ok(paths)
}

pub fn maybe_runtime(directory: &Path, dlss: bool, generation: bool) -> bool {
    directory.join(BRIDGE_NAME).is_file()
        && files(dlss, generation).all(|spec| directory.join(spec.name).is_file())
}
