use std::time::{Duration, Instant};

use anyhow::Context;
use eframe::{egui, wgpu};
use serde_json::Value;

use super::{GesturePreview, Result, TransformTool, authored, button, drive_tool, select};
use crate::viewport_test::benchmark_render_state;
use crate::{
    editor::{Editor, viewport::TransformSettings},
    preview::tick_time,
};
use zeph_render::{
    SceneTextureCache,
    editing::{EditCommand, EditSession},
};
use zeph_rhi::{AntiAliasing, TextureSlots, VisibilityMesh};

mod village;

const SCENE: &[u8] = br#"{
    "version":1,"title":"Scale viewport","default_scene":"workshop",
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"beacon","name":"Beacon","visual":{"type":"cube"}}
        ]}}]
}"#;
const WARMUP: usize = 24;
const SAMPLES: usize = 96;

#[test]
#[ignore = "requires a native wgpu viewport"]
fn resident_move_release_and_escape_keep_the_indexed_preview() -> Result<()> {
    let state = benchmark_render_state()?;
    let fixture = tempfile::tempdir()?;
    let mut scene: Value = serde_json::from_slice(SCENE)?;
    scene["scenes"][0]["hdr"] = serde_json::json!({});
    scene["scenes"][0]["source_mesh_coordinates"] = true.into();
    let mut editor = Editor::from_session(
        EditSession::read_manifest(serde_json::to_vec(&scene)?.as_slice())?,
        fixture.path(),
        Some(state),
    );
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Move,
        ..Default::default()
    })?;
    editor.update_preview();
    assert!(
        editor
            .active_scene_renderer()
            .unwrap()
            .uses_indexed_entities()
    );

    for (release, offset) in [(true, 20.0), (false, 35.0)] {
        let before = authored(&editor, "beacon").translation;
        select(&mut editor, &["beacon"]);
        let context = egui::Context::default();
        let center = drive_tool(&mut editor, &context, Vec::new())?;
        let start = center + egui::vec2(before[0] * 100.0, -before[1] * 100.0);
        drive_tool(&mut editor, &context, vec![button(start, true)])?;
        let moved = start + egui::vec2(offset, 0.0);
        drive_tool(
            &mut editor,
            &context,
            vec![egui::Event::PointerMoved(moved)],
        )?;
        assert!(matches!(
            editor.viewport_tools.gesture.as_ref().unwrap().preview,
            GesturePreview::Resident
        ));
        let changed = authored(&editor, "beacon").translation;
        assert_ne!(before, changed);
        if release {
            drive_tool(&mut editor, &context, vec![button(moved, false)])?;
        } else {
            editor.update_preview();
            drive_tool(
                &mut editor,
                &context,
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            )?;
        }
        assert!(!editor.has_gesture());
        assert!(editor.restart_preview.is_none());
        editor.update_preview();
        assert!(editor.preview_ready && editor.error.is_none());
        let pose = editor
            .active_scene_renderer()
            .unwrap()
            .authored_translations()
            .next()
            .unwrap()
            .1;
        assert_eq!(pose, if release { changed } else { before });
    }
    assert!(editor.session.can_undo());
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, "beacon").translation, [0.0; 3]);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu viewport"]
fn guide_only_move_release_keeps_indexed_pose_and_geometry() -> Result<()> {
    let state = benchmark_render_state()?;
    let device = state.device.clone();
    let fixture = tempfile::tempdir()?;
    let mut scene: Value = serde_json::from_slice(SCENE)?;
    scene["scenes"][0]["hdr"] = serde_json::json!({});
    scene["scenes"][0]["source_mesh_coordinates"] = true.into();
    let mut editor = Editor::from_session(
        EditSession::read_manifest(serde_json::to_vec(&scene)?.as_slice())?,
        fixture.path(),
        Some(state),
    );
    editor.anti_aliasing = AntiAliasing::Off;
    editor.set_workspace_preview_options(false, true, true)?;
    assert!(editor.extensions.current().fast_indexed_drag());
    assert!(!editor.lightweight_preview_active());
    select(&mut editor, &["beacon"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Move,
        ..Default::default()
    })?;
    let context = egui::Context::default();
    editor.sync_profiler_visibility(true);
    editor.update_preview();
    let initial = completed_sample(&mut editor, &context, &device)?;
    let (mesh, old_pose) = indexed_frame_pose(&mut editor)?;
    let original = editor.session.manifest_json()?;
    let revision = editor.session.revision();

    let start = drive_tool(&mut editor, &context, Vec::new())?;
    drive_tool(&mut editor, &context, vec![button(start, true)])?;
    let end = start + egui::vec2(50.0, 0.0);
    drive_tool(&mut editor, &context, vec![egui::Event::PointerMoved(end)])?;
    assert!(matches!(
        editor
            .viewport_tools
            .gesture
            .as_ref()
            .map(|gesture| gesture.preview),
        Some(GesturePreview::GuideOnly { indexed_move: true })
    ));
    let accepted = authored(&editor, "beacon").translation;
    assert!(accepted[0] > 0.0);
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.preview_pending && editor.viewport_tools.pending_indexed_update.is_none());
    assert!(editor.restart_preview.is_none());
    editor.update_preview();
    assert_eq!(
        completed_sample(&mut editor, &context, &device)?["id"],
        initial["id"]
    );
    let (held_mesh, held_pose) = indexed_frame_pose(&mut editor)?;
    assert!(mesh.same_allocation(&held_mesh));
    assert_eq!(held_pose, old_pose);

    drive_tool(&mut editor, &context, vec![button(end, false)])?;
    assert!(!editor.has_gesture());
    assert_eq!(editor.entities.selected(), Some("beacon"));
    assert_eq!(editor.session.revision(), revision + 1);
    assert!(editor.preview_pending && editor.viewport_tools.pending_indexed_update.is_none());
    assert!(editor.restart_preview.is_none());
    editor.update_preview();
    assert!(editor.preview_ready && editor.error.is_none());
    let released = completed_sample(&mut editor, &context, &device)?;
    assert_eq!(released["id"], initial["id"].as_u64().unwrap() + 1);
    let (released_mesh, moved_pose) = indexed_frame_pose(&mut editor)?;
    assert!(mesh.same_allocation(&released_mesh));
    assert_eq!(moved_pose[0], old_pose[0] + accepted[0]);
    assert_eq!(moved_pose[1..], old_pose[1..]);

    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.can_undo());
    assert_eq!(editor.session.manifest_json()?, original);
    editor.update_preview();
    assert!(editor.preview_ready && editor.error.is_none());
    let restored = completed_sample(&mut editor, &context, &device)?;
    assert_eq!(restored["id"], released["id"].as_u64().unwrap() + 1);
    assert_eq!(indexed_frame_pose(&mut editor)?.1, old_pose);
    Ok(())
}

fn indexed_frame_pose(editor: &mut Editor) -> Result<(VisibilityMesh, [f32; 4])> {
    let preview = editor
        .preview
        .as_mut()
        .context("missing viewport preview")?;
    let time = tick_time(preview.tick());
    let extent = preview.extent();
    let renderer = preview
        .scene_renderer_mut()
        .context("missing viewport scene")?;
    let project = editor.session.project();
    let mut textures = SceneTextureCache::default();
    let mut slots = TextureSlots::default();
    renderer.prepare_textures(project, &mut textures, |_| Ok(slots.insert(())))?;
    renderer
        .frame_at_current_pose(project, extent, time)?
        .with_textures(&textures, None, |frame| {
            let indexed = frame.visibility.context("missing indexed submission")?;
            let mesh = indexed.mesh().context("missing indexed geometry")?;
            let [instance] = indexed.instances() else {
                anyhow::bail!("expected one indexed instance");
            };
            Ok((mesh.clone(), instance.center_half_size))
        })
}

fn completed_sample(
    editor: &mut Editor,
    context: &egui::Context,
    device: &wgpu::Device,
) -> Result<Value> {
    for _ in 0..3 {
        device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        })?;
        editor.poll_profiler(context);
        let report = editor.inspect_profiler(1)?;
        let sample = &report["samples"][0];
        if sample["gpu_viewport_ns"].is_number() {
            return Ok(sample.clone());
        }
    }
    anyhow::bail!("viewport timestamp readback did not complete")
}

#[test]
#[ignore = "native GPU editor drag measurement"]
fn workbench_native_drag_trace() -> Result<()> {
    let state = benchmark_render_state()?;
    let device = state.device.clone();
    let fixture = tempfile::tempdir()?;
    let mut editor = Editor::from_session(
        EditSession::read_manifest(SCENE)?,
        fixture.path(),
        Some(state),
    );
    editor.anti_aliasing = AntiAliasing::Off;
    select(&mut editor, &["beacon"]);
    editor.set_transform_settings(TransformSettings {
        tool: TransformTool::Move,
        ..Default::default()
    })?;
    let context = egui::Context::default();
    editor.sync_profiler_visibility(true);
    editor.update_preview();
    let initial = completed_sample(&mut editor, &context, &device)?;
    let initial_id = initial["id"].as_u64().unwrap();
    let center = drive_tool(&mut editor, &context, Vec::new())?;
    drive_tool(
        &mut editor,
        &context,
        vec![egui::Event::PointerMoved(center), button(center, true)],
    )?;

    let mut input_to_submission = Vec::with_capacity(SAMPLES);
    let mut viewport_cpu = Vec::with_capacity(SAMPLES);
    let mut viewport_gpu = Vec::with_capacity(SAMPLES);
    let mut position = center;
    for frame in 0..WARMUP + SAMPLES {
        position = center + egui::vec2(20.0 + (frame % 23) as f32, 0.0);
        let events = vec![egui::Event::PointerMoved(position)];
        let start = Instant::now();
        drive_tool(&mut editor, &context, events)?;
        editor.update_preview();
        let ns = start.elapsed().as_nanos() as u64;
        assert!(editor.has_gesture() && editor.error.is_none());
        assert!(!editor.session.is_dirty());
        let sample = completed_sample(&mut editor, &context, &device)?;
        assert_eq!(
            sample["id"].as_u64().unwrap(),
            initial_id + frame as u64 + 1
        );
        assert!(authored(&editor, "beacon").translation[0] > 0.0);
        if frame >= WARMUP {
            input_to_submission.push(ns);
            viewport_cpu.push(sample["viewport_cpu_ns"].as_u64().unwrap());
            viewport_gpu.push(sample["gpu_viewport_ns"].as_f64().unwrap());
        }
    }
    drive_tool(&mut editor, &context, vec![button(position, false)])?;
    assert!(editor.session.is_dirty() && !editor.has_gesture());
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, "beacon").translation, [0.0; 3]);
    assert!(!editor.session.can_undo());
    editor.update_preview();
    let idle_id = completed_sample(&mut editor, &context, &device)?["id"].clone();
    for _ in 0..SAMPLES {
        editor.update_preview();
        editor.poll_profiler(&context);
    }
    let idle = editor.inspect_profiler(1)?;
    assert_eq!(idle["samples"][0]["id"], idle_id);
    println!(
        "EDITOR_NATIVE_SCALE_V1 {}",
        serde_json::json!({
            "fixture": "cube_drag",
            "warmup": WARMUP,
            "input_to_submission_ns": input_to_submission,
            "viewport_cpu_ns": viewport_cpu,
            "viewport_gpu_ns": viewport_gpu,
            "idle_calls": SAMPLES,
            "idle_new_submissions": 0,
            "adapter": idle["resources"]["adapter"],
            "width": idle["resources"]["viewport_width"],
            "height": idle["resources"]["viewport_height"],
            "anti_aliasing": idle["resources"]["anti_aliasing"]
        })
    );
    Ok(())
}
