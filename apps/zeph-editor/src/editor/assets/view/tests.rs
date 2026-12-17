use super::*;

#[test]
fn raster_source_switches_suggested_ids_between_texture_and_environment() -> anyhow::Result<()> {
    for extension in ["png", "jpg", "JPEG"] {
        let path = PathBuf::from(format!("source/Studio Panorama.{extension}"));
        let kind = BrowserKind::import_kind(&path).unwrap();
        assert_eq!(kind, BrowserKind::Texture);
        let mut form = ImportForm::default();
        form.use_source(&path, kind);
        assert_eq!(form.id, "texture/studio-panorama");

        form.kind = Some(BrowserKind::Environment);
        form.suggest_id();
        assert_eq!(form.id, "environment/studio-panorama");
        ImportRequest {
            kind: form.kind.unwrap(),
            id: AssetId::parse(&form.id)?,
            source: path.clone(),
            cooker: None,
            mesh_lods: false,
            texture_encoding: None,
        }
        .validate()?;

        form.id = "environment/custom-name".into();
        form.kind = Some(BrowserKind::Texture);
        form.suggest_id();
        assert_eq!(form.id, "environment/custom-name");
        assert_eq!(form.source, path_label(&path));
    }
    Ok(())
}
