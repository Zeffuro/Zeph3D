use super::*;

const EXTENSION: &str = "KHR_materials_emissive_strength";

#[test]
fn gltf_emissive_strength_scales_linear_factor_and_preserves_srgb_texture() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("mesh.gltf");
    let id = AssetId::parse("mesh/emissive-strength")?;
    let (mut document, buffer) = triangle();
    let (rgba, image) = png()?;
    fs::write(directory.path().join("mesh.bin"), &buffer)?;
    fs::write(directory.path().join("image.png"), image)?;
    let material = json!({
        "emissiveFactor": [0.25, 0.5, 1.0],
        "emissiveTexture": { "index": 0, "texCoord": 1 }
    });
    let mut baseline: Option<Vec<u8>> = None;
    let mut texture_id: Option<AssetId> = None;
    for (extension, expected) in [
        (None, [0.25, 0.5, 1.0]),
        (Some(json!({})), [0.25, 0.5, 1.0]),
        (Some(json!({ "emissiveStrength": 1 })), [0.25, 0.5, 1.0]),
        (Some(json!({ "emissiveStrength": 0 })), [0.0; 3]),
        (Some(json!({ "emissiveStrength": 0.5 })), [0.125, 0.25, 0.5]),
        (Some(json!({ "emissiveStrength": 4 })), [1.0, 2.0, 4.0]),
    ] {
        document["materials"][0] = material.clone();
        if let Some(extension) = extension {
            document["extensionsUsed"] = json!([EXTENSION]);
            document["extensionsRequired"] = json!([EXTENSION]);
            document["materials"][0]["extensions"][EXTENSION] = extension;
        }
        fs::write(&source, serde_json::to_vec(&document)?)?;
        let cooked = cook(&source, &id)?;
        let asset = Asset::decode(&cooked)?;
        let mesh = Mesh::decode(&asset)?;
        let materials = mesh
            .imported_materials()
            .context("emissive material slot")?;
        let imported = &materials.materials[0];
        let actual_texture = imported.emissive_texture.as_ref().context("emissive map")?;
        let texture = materials.textures[actual_texture].transcode(false)?;
        assert_eq!(imported.emissive, expected);
        assert_eq!(
            actual_texture.as_str(),
            texture_id
                .get_or_insert_with(|| actual_texture.clone())
                .as_str()
        );
        assert!(texture.srgb);
        assert_eq!(texture.mips[0], rgba);
        if expected == [0.25, 0.5, 1.0] {
            assert_eq!(
                asset.payload,
                baseline
                    .get_or_insert_with(|| asset.payload.to_vec())
                    .as_slice()
            );
        }
        if expected == [1.0, 2.0, 4.0] {
            let mut glb = document.clone();
            glb["buffers"][0].as_object_mut().unwrap().remove("uri");
            let bundled = directory.path().join("mesh.glb");
            write_glb(&bundled, &glb, buffer.clone())?;
            let bundled = cook(&bundled, &id)?;
            assert_eq!(Asset::decode(&bundled)?.payload, asset.payload);
        }
    }
    Ok(())
}

#[test]
fn gltf_emissive_strength_rejects_bad_strength_and_factor_even_when_disabled() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("mesh.gltf");
    let (mut document, buffer) = triangle();
    fs::write(directory.path().join("mesh.bin"), buffer)?;
    document["extensionsUsed"] = json!([EXTENSION]);
    for (factor, strength, message) in [
        (
            json!([0, 0, 0]),
            json!(-0.25),
            "emissiveStrength must be finite and nonnegative",
        ),
        (
            json!([0, 0, 0]),
            json!(1e100),
            "emissiveStrength must be finite and nonnegative",
        ),
        (json!([0, 0, 0]), json!("bright"), "parse glTF"),
        (
            json!([1.25, 0, 0]),
            json!(0),
            "emissiveFactor outside 0..=1",
        ),
        (
            json!([0, -0.5, 0]),
            json!(0),
            "emissiveFactor outside 0..=1",
        ),
    ] {
        document["materials"][0] = json!({ "emissiveFactor": factor });
        document["materials"][0]["extensions"][EXTENSION] = json!({ "emissiveStrength": strength });
        assert_rejected(&source, &document, message)?;
    }
    Ok(())
}
