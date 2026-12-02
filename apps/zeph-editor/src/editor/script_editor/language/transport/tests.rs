use super::*;

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn script_hover_keeps_a_cancelled_server_and_reports_a_disconnected_one() -> Result<()> {
    let project = tempfile::tempdir()?;
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let cancelled = AtomicBool::new(true);
    let uri = Url::from_file_path(project.path().join("probe.luau")).unwrap();
    let params =
        json!({"textDocument": {"uri": uri.as_str()}, "position": {"line": 0, "character": 6}});
    assert!(server.request_hover(params.clone(), &cancelled)?.is_null());

    cancelled.store(false, Ordering::Relaxed);
    server.notify(
        "textDocument/didOpen",
        json!({"textDocument": {
            "uri": uri.as_str(), "languageId": "luau", "version": 1, "text": "local height: number = 1"
        }}),
    )?;
    assert!(!server.request_hover(params.clone(), &cancelled)?["contents"].is_null());
    server.child.kill()?;
    server.child.wait()?;
    assert!(server.request_hover(params, &cancelled).is_err());
    Ok(())
}
