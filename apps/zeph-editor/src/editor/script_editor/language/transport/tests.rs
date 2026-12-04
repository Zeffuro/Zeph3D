use super::*;

#[test]
#[cfg(feature = "luau")]
#[ignore = "requires a local luau-lsp executable"]
fn luau_reports_writes_to_typed_read_only_fields() -> Result<()> {
    use super::super::{Job, ServerProject, Work, Worker, WorkerReply, diagnostics::Severity};

    zeph_showcase_game::register()?;
    let project = tempfile::tempdir()?;
    let worker = Worker::start(
        ServerProject::Luau {
            executable: find_executable()?,
            root: project.path().to_owned(),
        },
        eframe::egui::Context::default(),
    )?;
    let uri = Url::from_file_path(project.path().join("patrol.luau")).unwrap();
    let valid = r#"--!strict
type Settings = {rate: number, reverse: boolean}
local update: ZephConfiguredUpdate<Settings> = function(_, actors, _, settings)
    local guard = assert(entities.guard)
    local patrol = assert(guard:component("showcase/patrol"))
    local alias = patrol
    local distance: number = alias.distance
    patrol.speed += distance
    patrol.enabled = false
    local stats = {distance = 0}
    stats.distance = 10
    return {{actors[1].id, settings.rate + stats.distance, 0, 0}}
end
return update
"#;
    let writes = "    alias.distance = 1\n    patrol[\"distance\"] = 2\n    patrol.distance += 3\n";
    let writes_at = valid.find("    return {{").unwrap();
    let first = valid[..writes_at].lines().count();
    let invalid = format!("{}{writes}{}", &valid[..writes_at], &valid[writes_at..]);
    let analyses = [
        (
            1,
            valid,
            Some(valid.find("alias.distance").unwrap() + "alias.".len()),
        ),
        (2, &invalid, None),
        (
            3,
            valid,
            Some(valid.find("settings.rate").unwrap() + "settings.".len()),
        ),
    ];
    let receive = || {
        worker
            .replies
            .recv_timeout(Duration::from_secs(12))?
            .map_err(anyhow::Error::msg)
    };
    for (revision, source, cursor) in analyses {
        worker
            .jobs
            .send(Work::Analyze(Job {
                uri: uri.clone(),
                text: source.into(),
                revision,
                cursor,
                overlays: Vec::new(),
            }))
            .map_err(|_| anyhow::anyhow!("Luau worker closed"))?;
        let reply = loop {
            if let WorkerReply::Analysis(reply) = receive()? {
                break reply;
            }
        };
        assert_eq!(reply.revision, revision);
        let mut labels: Vec<_> = reply
            .completions
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        labels.sort_unstable();
        assert_eq!(
            labels,
            match revision {
                1 => &["distance", "enabled", "range", "speed"][..],
                3 => &["rate", "reverse"][..],
                _ => &[][..],
            }
        );
        worker
            .jobs
            .send(Work::Diagnose(revision))
            .map_err(|_| anyhow::anyhow!("Luau worker closed"))?;
        let WorkerReply::Diagnostics(mut diagnostics) = receive()? else {
            anyhow::bail!("Expected primary diagnostics")
        };
        let checks = match receive()? {
            WorkerReply::ReadOnlyDiagnostics(checks) => checks,
            WorkerReply::DiagnosticsUnavailable(error) => anyhow::bail!("{error}"),
            _ => anyhow::bail!("Expected read-only diagnostics"),
        };
        assert_eq!(checks.revision, revision);
        diagnostics.extend(checks);
        let messages: Vec<_> = diagnostics.items.iter().map(|item| &item.message).collect();
        if revision != 2 {
            assert!(messages.is_empty(), "{messages:?}");
            continue;
        }
        assert_eq!(diagnostics.items.len(), 3, "{messages:?}");
        for line in first..first + 3 {
            assert!(
                diagnostics.items.iter().any(|item| item.line == line
                    && item.severity == Severity::Error
                    && item.message.contains("distance")
                    && item.message.contains("read-only")),
                "{messages:?}"
            );
        }
    }
    Ok(())
}

#[test]
#[cfg(feature = "luau")]
#[ignore = "requires a local luau-lsp executable"]
fn luau_reports_assignment_to_current_animation_state() -> Result<()> {
    use super::super::{OpenDocuments, diagnostics::Severity};

    let project = tempfile::tempdir()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut server =
        Server::start_read_only_checks(&find_executable()?, project.path(), cancelled)?;
    let uri = Url::from_file_path(project.path().join("animation.luau")).unwrap();
    let source = r#"--!strict
return function()
    local target = assert(entities.target)
    local animator = assert(target:component("zeph/animation-state-machine"))
    animator.armed = true
    animator.state = "Idle"
    return {}
end
"#;
    OpenDocuments::default().sync(&mut server, &uri, &Arc::from(source), 1, Vec::new())?;
    let response = server.request(
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": uri.as_str()}}),
    )?;
    let checks = super::super::Diagnostics::read_only(1, source, response);
    let [assignment] = checks.items.as_slice() else {
        anyhow::bail!("Expected one read-only error");
    };
    assert_eq!(assignment.severity, Severity::Error);
    assert_eq!(assignment.line, 5);
    assert!(assignment.message.contains("state") && assignment.message.contains("read-only"));
    Ok(())
}

#[test]
#[cfg(feature = "luau")]
#[ignore = "requires a local luau-lsp executable"]
fn luau_runtime_ray_completion_and_hover_use_shipped_definitions() -> Result<()> {
    use super::super::{Job, OpenDocuments, Source, analyze};

    let project = tempfile::tempdir()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut server = Server::start(&find_executable()?, project.path(), cancelled.clone())?;
    let mut open = OpenDocuments::default();
    let uri = Url::from_file_path(project.path().join("probe.luau")).unwrap();
    let text = r#"--!strict
return function()
    local hit = physics.raycast3d({x=0,y=0,z=4}, {x=0,y=0,z=-1}, 8)
    if hit and hit.entity then
        local target = hit.entity
        local explicit = target:child(1) or target
        local animator = explicit:component("zeph/animation-state-machine")
        if animator then
            local state: string = animator.state
            animator.armed = state == "Idle"
        end
        target:set_outline_enabled(true)
    end
    return {}
end
"#;
    let member = text.find("physics.").unwrap() + "physics.".len();
    let result = analyze(
        &mut server,
        &mut open,
        Job {
            uri: uri.clone(),
            text: text.into(),
            revision: 1,
            cursor: Some(member),
            overlays: Vec::new(),
        },
    )?;
    assert!(
        result
            .completions
            .iter()
            .any(|item| item.label == "raycast3d")
    );
    let child = text.find("target:child").unwrap() + "target:".len();
    let members = analyze(
        &mut server,
        &mut open,
        Job {
            uri: uri.clone(),
            text: text.into(),
            revision: 2,
            cursor: Some(child),
            overlays: Vec::new(),
        },
    )?;
    assert!(members.completions.iter().any(|item| item.label == "child"));
    let document = json!({"textDocument": {"uri": uri.as_str()}});
    let hover = server.request_hover(
        json!({
            "textDocument": document["textDocument"],
            "position": Source::new(text).position(member + 1).unwrap()
        }),
        &cancelled,
    )?;
    assert!(
        hover["contents"].to_string().contains("fixed update"),
        "{hover}"
    );
    let report = server.request("textDocument/diagnostic", document)?;
    assert!(
        report["items"].as_array().is_some_and(Vec::is_empty),
        "{report}"
    );
    Ok(())
}

#[test]
#[cfg(feature = "luau")]
#[ignore = "requires a local luau-lsp executable"]
fn luau_runtime_registered_component_fields_offer_typed_completion_and_read_only_checks()
-> Result<()> {
    use super::super::{Job, OpenDocuments, Source, analyze, diagnostics::Severity};

    zeph_showcase_game::register()?;
    let project = tempfile::tempdir()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let executable = find_executable()?;
    let mut server = Server::start(&executable, project.path(), cancelled.clone())?;
    let mut open = OpenDocuments::default();
    let uri = Url::from_file_path(project.path().join("probe.luau")).unwrap();
    let text = r#"--!strict
return function(entity: ZephRuntimeEntity, component_id: string)
    local patrol = assert(entity:component("showcase/patrol"))
    patrol.speed = patrol.distance + 1
    patrol.enabled = true
    local unknown = entity:component(component_id)
    if unknown then
        local value = unknown["speed"]
        if type(value) == "number" then
            unknown["speed"] = value + 1
        end
    end
    return {}
end
"#;
    let member = text.find("patrol.speed").unwrap() + "patrol.".len();
    let result = analyze(
        &mut server,
        &mut open,
        Job {
            uri: uri.clone(),
            text: text.into(),
            revision: 1,
            cursor: Some(member),
            overlays: Vec::new(),
        },
    )?;
    let labels: Vec<_> = result
        .completions
        .iter()
        .map(|item| item.label.as_str())
        .collect();
    for field in ["speed", "distance", "enabled", "range"] {
        assert!(labels.contains(&field), "{labels:?}");
    }
    let document = json!({"textDocument": {"uri": uri.as_str()}});
    let hover = server.request_hover(
        json!({
            "textDocument": document["textDocument"],
            "position": Source::new(text).position(member + 1).unwrap()
        }),
        &cancelled,
    )?;
    assert!(
        hover["contents"].to_string().contains("Travel speed"),
        "{hover}"
    );
    let report = server.request("textDocument/diagnostic", document.clone())?;
    assert!(
        report["items"].as_array().is_some_and(Vec::is_empty),
        "{report}"
    );

    let mut checking = Server::start_read_only_checks(&executable, project.path(), cancelled)?;
    let invalid = text.replace("    patrol.enabled = true", "    patrol.distance = 6");
    OpenDocuments::default().sync(
        &mut checking,
        &uri,
        &Arc::from(invalid.as_str()),
        1,
        Vec::new(),
    )?;
    let report = checking.request("textDocument/diagnostic", document)?;
    let checks = super::super::Diagnostics::read_only(1, &invalid, report);
    let [assignment] = checks.items.as_slice() else {
        anyhow::bail!("Expected one read-only error");
    };
    assert_eq!(assignment.severity, Severity::Error);
    assert_eq!(assignment.line, 4);
    assert!(assignment.message.contains("distance") && assignment.message.contains("read-only"));
    Ok(())
}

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
