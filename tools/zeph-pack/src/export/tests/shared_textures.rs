use super::*;

const EMBEDDED_MESH: &[u8] =
    include_bytes!("../../../../../projects/showcase/assets/mesh/imported-material-panel.zasset");

#[test]
fn shared_mesh_texture_is_validated_and_exported_at_its_canonical_path() -> Result<()> {
    let fixture = Fixture::new()?;
    let asset = Asset::decode(EMBEDDED_MESH)?;
    let original = Mesh::decode(&asset)?;
    let materials = original.imported_materials().unwrap();
    let (id, texture) = materials.textures.first_key_value().unwrap();
    let encoded = encode(
        id,
        AssetKind::Texture,
        Texture::SCHEMA_VERSION,
        &[],
        texture.ktx2(),
    )?;
    let write_mesh = |target: &[u8]| -> Result<()> {
        let dependencies = [dependency(target, DependencyKind::Asset)?];
        let mut textures = materials.textures.clone();
        textures.remove(id);
        let mesh = Mesh::decode(&asset)?.with_material_dependencies(
            MeshMaterials {
                primitive_materials: materials.primitive_materials.clone(),
                materials: materials.materials.clone(),
                textures,
            },
            &dependencies,
        )?;
        let mesh_id = AssetId::parse("mesh/beacon")?;
        fixture.write_asset(
            mesh_id.as_str(),
            &encode(
                &mesh_id,
                AssetKind::Mesh,
                mesh.schema_version(),
                &dependencies,
                &mesh.encode_payload(),
            )?,
        )
    };

    write_mesh(&encoded)?;
    let missing = fixture.pack().unwrap_err();
    assert!(format!("{missing:#}").contains(&format!("{id} is missing")));
    fixture.assert_absent()?;

    let wrong = mesh(id.as_str(), &[], 1.0)?;
    fixture.write_asset(id.as_str(), &wrong)?;
    let stale = fixture.pack().unwrap_err();
    assert!(format!("{stale:#}").contains("stale dependency hash"));
    fixture.assert_absent()?;

    write_mesh(&wrong)?;
    let wrong_kind = fixture.pack().unwrap_err();
    assert!(format!("{wrong_kind:#}").contains("is not a texture"));
    fixture.assert_absent()?;

    fs::remove_file(fixture.project.join(ASSETS).join(id.relative_path()))?;
    let moved = fixture.project.join(ASSETS).join("shared maps");
    fs::create_dir(&moved)?;
    fs::write(moved.join("Material Texture.zasset"), &encoded)?;
    write_mesh(&encoded)?;
    fixture.pack()?;
    assert_eq!(
        fs::read(fixture.output.join(ASSETS).join(id.relative_path()))?,
        encoded
    );
    assert!(!fixture.output.join(ASSETS).join("shared maps").exists());
    let installed = Project::load(&fixture.output)?;
    assert_eq!(
        installed
            .texture_assets()
            .collect::<std::collections::BTreeMap<_, _>>(),
        materials.textures.iter().collect()
    );
    Ok(())
}
