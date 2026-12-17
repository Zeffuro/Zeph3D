use zeph_asset::{CookedAssetDir, Dependency};

use super::*;

fn shared_dependencies(bytes: &[u8]) -> Result<Vec<Dependency>> {
    Ok(Asset::decode(bytes)?
        .dependencies
        .into_iter()
        .filter(|dependency| dependency.kind == DependencyKind::Asset)
        .collect())
}

#[test]
#[ignore = "requires the Khronos KTX encoder"]
fn shared_mesh_encoding_separates_cache_entries_and_protects_cutouts() -> Result<()> {
    use zeph_asset::TextureEncoding::{Etc1s, Rgba8, Uastc};

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let input = root.join("mesh.gltf");
    let cache = root.join("cache");
    fs::create_dir(&cache)?;
    let shared = SharedTextures::open(&root.join("assets"), Some(&cache))?;
    let id = AssetId::parse("mesh/textured")?;
    let (mut document, buffer) = triangle();
    document["materials"][0]["occlusionTexture"] = json!({"index":0,"texCoord":1});
    fs::write(root.join("mesh.bin"), buffer)?;
    let image = image::RgbaImage::from_fn(256, 256, |x, y| {
        image::Rgba([x as u8, y as u8, 120, (x ^ y) as u8])
    });
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&image, 256, 256, ExtendedColorType::Rgba8)?;
    fs::write(root.join("image.png"), png)?;
    let cook = |name: &str| -> Result<_> {
        let policy = MeshTextures::new(Some(name.into()), None)?;
        let bytes = cook_internal(&input, &id, false, Some(&shared), &policy)?;
        let mut codecs = [Rgba8; 2];
        let deps = shared_dependencies(&bytes)?;
        assert_eq!(deps.len(), 2);
        for dep in deps {
            let texture = shared.directory.load_shared_texture(&dep)?;
            codecs[usize::from(texture.srgb())] = texture.encoding();
        }
        Ok((bytes, codecs))
    };
    fs::write(&input, serde_json::to_vec(&document)?)?;
    let original = cook("rgba8")?;
    assert_eq!(original.1, [Rgba8, Rgba8]);
    let automatic = cook("auto")?;
    assert_eq!(automatic.1, [Rgba8, Uastc]);
    assert_eq!(cook("uastc")?.1, [Uastc, Uastc]);
    assert_eq!(cook("etc1s")?.1, [Etc1s, Etc1s]);
    assert_eq!(cook("rgba8")?, original);
    assert_eq!(cook("auto")?, automatic);
    assert_eq!(fs::read_dir(&cache)?.count(), 6);

    document["materials"][0]["alphaMode"] = json!("MASK");
    fs::write(&input, serde_json::to_vec(&document)?)?;
    assert_eq!(cook("auto")?.1, [Rgba8, Rgba8]);
    assert_eq!(cook("balanced")?.1, [Rgba8, Uastc]);
    Ok(())
}

#[test]
fn shared_texture_cache_reuses_exact_sources_by_transfer() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let input = root.join("mesh.gltf");
    let reference = root.join("reference");
    let shared = root.join("assets");
    let cache = root.join("memo");
    fs::create_dir(&cache)?;
    let (mut document, buffer) = triangle();
    let (mut pixels, png) = png()?;
    fs::write(root.join("mesh.bin"), buffer)?;
    fs::write(root.join("image.png"), &png)?;
    fs::write(&input, serde_json::to_vec(&document)?)?;
    let first = AssetId::parse("mesh/first")?;
    let first_cook = cook_shared(&input, &first, false, &shared, Some(&cache))?;
    let first_deps = shared_dependencies(&first_cook)?;
    assert_eq!(first_deps.len(), 1);
    assert_eq!(fs::read_dir(&cache)?.count(), 1);

    document["images"][0]["uri"] = json!("copy.png");
    document["materials"][0]["occlusionTexture"] = json!({"index":0,"texCoord":1});
    fs::write(root.join("copy.png"), &png)?;
    fs::write(&input, serde_json::to_vec(&document)?)?;
    let second = AssetId::parse("mesh/second")?;
    let baseline = cook_shared(&input, &second, false, &reference, None)?;
    let first_cached = cook_shared(&input, &second, false, &shared, Some(&cache))?;
    assert_eq!(first_cached, baseline);
    assert_eq!(
        cook_shared(&input, &second, false, &shared, Some(&cache))?,
        baseline
    );
    let deps = shared_dependencies(&first_cached)?;
    assert_eq!(deps.len(), 2);
    assert!(deps.contains(&first_deps[0]));
    let shared_dir = CookedAssetDir::open(&shared)?;
    let mut transfers = Vec::new();
    for dep in &deps {
        transfers.push(shared_dir.load_shared_texture(dep)?.srgb());
        let path = dep.id.relative_path();
        assert_eq!(
            fs::read(shared.join(&path))?,
            fs::read(reference.join(&path))?
        );
    }
    transfers.sort_unstable();
    assert_eq!(transfers, [false, true]);
    assert_eq!(fs::read_dir(&cache)?.count(), 2);

    pixels[0] = 42;
    let mut edited = Vec::new();
    PngEncoder::new(&mut edited).write_image(&pixels, 3, 2, ExtendedColorType::Rgba8)?;
    fs::write(root.join("copy.png"), &edited)?;
    let changed = cook_shared(&input, &second, false, &shared, Some(&cache))?;
    assert_eq!(
        changed,
        cook_shared(&input, &second, false, &reference, None)?
    );
    assert!(
        shared_dependencies(&changed)?
            .iter()
            .all(|dep| !deps.contains(dep))
    );
    assert_eq!(fs::read_dir(&cache)?.count(), 4);
    Ok(())
}

#[test]
fn shared_texture_cache_rechecks_source_and_rejects_corrupt_hits() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let input = root.join("mesh.gltf");
    let shared = root.join("assets");
    let cache = root.join("memo");
    fs::create_dir(&cache)?;
    let (mut document, buffer) = triangle();
    document["materials"][0]["occlusionTexture"] = json!({"index":0,"texCoord":1});
    let baseline_document = serde_json::to_vec(&document)?;
    let (_, png) = png()?;
    fs::write(root.join("mesh.bin"), buffer)?;
    fs::write(root.join("image.png"), png)?;
    fs::write(&input, &baseline_document)?;
    let id = AssetId::parse("mesh/cached")?;
    let cook = || cook_shared(&input, &id, false, &shared, Some(&cache));
    let dependencies = shared_dependencies(&cook()?)?;

    document["images"][0]["mimeType"] = json!("image/jpeg");
    fs::write(&input, serde_json::to_vec(&document)?)?;
    assert!(format!("{:#}", cook().unwrap_err()).contains("do not match its MIME type"));
    fs::write(&input, baseline_document)?;

    let memo_files: Vec<_> = fs::read_dir(&cache)?.collect::<std::io::Result<_>>()?;
    let path = |suffix: &str| {
        memo_files
            .iter()
            .find(|file| file.file_name().to_string_lossy().ends_with(suffix))
            .map(fs::DirEntry::path)
            .context("expected cache record")
    };
    let srgb = path("-srgb.json")?;
    let original = fs::read(&srgb)?;
    fs::copy(path("-linear.json")?, &srgb)?;
    assert!(format!("{:#}", cook().unwrap_err()).contains("source and transfer key"));
    fs::write(&srgb, original)?;

    let damaged = shared.join(dependencies[0].id.relative_path());
    let mut asset = fs::read(&damaged)?;
    *asset.last_mut().context("expected texture payload")? ^= 1;
    fs::write(damaged, asset)?;
    assert!(format!("{:#}", cook().unwrap_err()).contains("asset content hash mismatch"));
    Ok(())
}
