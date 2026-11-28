use super::*;

#[test]
fn nvidia_toggle_dispatches_and_saves_from_an_unconfigured_project() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    write_fixture(&manifest)?;
    let project_id = "bf1850cb-874e-4d96-8203-7739f3f5b5e5";
    let configuration = json!({"version":"2.14.16","frame_generation":true});
    let commands = [
        json!({
            "kind":"invoke",
            "action":"set_nvidia_settings",
            "edit":{
                "command":"set_nvidia_settings",
                "project_id":project_id,
                "configuration":configuration
            }
        }),
        json!({"kind":"invoke","action":"save"}),
    ];
    for reply in request_all(&manifest, &commands)? {
        assert!(reply.get("error").is_none(), "{reply}");
    }
    let saved: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    assert_eq!(saved["project_id"], project_id);
    assert_eq!(saved["nvidia"], configuration);
    let reopened = request_all(&manifest, &[json!({"kind":"inspect"})])?;
    assert!(reopened[0].get("error").is_none());
    Ok(())
}
