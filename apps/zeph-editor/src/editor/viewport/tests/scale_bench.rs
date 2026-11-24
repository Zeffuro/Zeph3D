use std::time::{Duration, Instant};

use eframe::{egui, wgpu};
use serde_json::Value;

use super::{Result, TransformTool, authored, button, drive_tool, select};
use crate::editor::{Editor, viewport::TransformSettings};
use crate::viewport_test::benchmark_render_state;
use zeph_render::editing::{EditCommand, EditSession};
use zeph_rhi::AntiAliasing;

const SCENE: &[u8] = br#"{
    "version":1,"title":"Scale viewport","default_scene":"workshop",
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"beacon","name":"Beacon","visual":{"type":"cube"}}
        ]}}]
}"#;
const WARMUP: usize = 24;
const SAMPLES: usize = 96;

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
