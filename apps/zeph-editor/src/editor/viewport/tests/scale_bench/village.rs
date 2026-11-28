use std::{path::PathBuf, time::Instant};

use anyhow::{Context, ensure};
use eframe::{egui, wgpu};
use serde_json::{Value, json};
use zeph_render::editing::{EditCommand, EditSession};
use zeph_rhi::AntiAliasing;

use super::completed_sample;
use super::{
    Editor, GesturePreview, Result, TransformSettings, TransformTool, authored, button, select,
};
use crate::{editor::viewport::gizmo, preview::Preview, viewport_test::benchmark_render_state};

const PROP: &str = "node-0455";
const WARMUP: usize = 8;
const SAMPLES: usize = 24;

#[cfg(feature = "profile-spans")]
const VIEWPORT_SCOPES: &[&str] = &[
    "Preview transform edit",
    "Complete viewport transform",
    "Commit transform edit",
    "Refresh transform selection",
    "Prepare indexed translation",
    "Update indexed translation",
    "Finish indexed translation",
    "Update indexed deformation",
    "Editor rebuild preview scene",
    "Prepare scene renderer",
    "Build scene world",
    "Pack authored indexed geometry",
    "Replace singleton indexed geometry",
    "Check authored indexed budget",
    "Editor render preview sample",
    "Scene advance and extraction",
    "wgpu viewport encode and submit",
    "wgpu prepare offscreen frame",
    "wgpu prepare visibility",
    "Validate indexed blend groups",
    "Update indexed blend centers",
    "Compact indexed blend groups",
    "indexed shadow tree build",
    "indexed shadow tree refit",
    "indexed shadow tile select",
    "indexed shadow tile pack",
    "wgpu indexed shadow uploads",
    "wgpu HDR record commands",
    "wgpu viewport queue submit",
    "wgpu viewport submission diagnostics",
    "Reuse authored index buffer",
];

#[test]
#[ignore = "requires a native wgpu viewport and the external Village manifest"]
fn village_move_viewport_gesture_trace() -> Result<()> {
    village_viewport_drag(TransformTool::Move, GesturePreview::Resident)
}

#[test]
#[ignore = "requires a native wgpu viewport and the external Village manifest"]
fn village_guide_move_viewport_gesture_trace() -> Result<()> {
    village_viewport_drag(
        TransformTool::Move,
        GesturePreview::GuideOnly { indexed_move: true },
    )
}

#[test]
#[ignore = "requires a native wgpu viewport and the external Village manifest"]
fn village_rotate_viewport_gesture_trace() -> Result<()> {
    village_viewport_drag(TransformTool::Rotate, GesturePreview::IndexedDeformation)
}

#[test]
#[ignore = "requires a native wgpu viewport and the external Village manifest"]
fn village_scale_viewport_gesture_trace() -> Result<()> {
    village_viewport_drag(TransformTool::Scale, GesturePreview::IndexedDeformation)
}

fn village_viewport_drag(tool: TransformTool, expected_preview: GesturePreview) -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("ZEPH_VILLAGE_MANIFEST").context("Set ZEPH_VILLAGE_MANIFEST")?,
    );
    let session = EditSession::load_manifest(&path)?;
    let manifest = session.manifest_json()?;
    let state = benchmark_render_state()?;
    let device = state.device.clone();
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(session, scratch.path(), Some(state));
    assert_eq!(editor.selected, "village-static");
    assert!(!editor.lightweight_preview_active());
    let guide_only = expected_preview.is_guide_only();
    if guide_only {
        editor.set_workspace_preview_options(false, true, true)?;
    }
    assert_eq!(editor.extensions.current().fast_indexed_drag(), guide_only);
    editor.anti_aliasing = AntiAliasing::Off;
    editor.select_scene_camera(Some("finished-look".into()))?;
    select(&mut editor, &[PROP]);
    editor.sync_profiler_visibility(true);

    #[cfg(feature = "profile-spans")]
    let profile = std::env::var_os("ZEPH_VILLAGE_VIEWPORT_PROFILE")
        .map(|_| crate::scope_profile::start(VIEWPORT_SCOPES));
    let context = egui::Context::default();
    editor.set_transform_settings(TransformSettings {
        tool,
        ..Default::default()
    })?;
    let cursor = calibrate_cursor_path(&mut editor, &context, tool)?;
    let initial = completed_sample(&mut editor, &context, &device)?;
    let report = editor.inspect_profiler(1)?;
    let resources = &report["resources"];
    assert_eq!(resources["viewport_width"], 960);
    assert_eq!(resources["viewport_height"], 600);
    assert!(
        editor
            .active_scene_renderer()
            .unwrap()
            .uses_indexed_entities()
    );

    let frames = held_drag(
        &mut editor,
        &context,
        &device,
        &cursor,
        &initial,
        expected_preview,
        #[cfg(feature = "profile-spans")]
        profile.is_some(),
    )?;
    let after = authored(&editor, PROP);
    #[cfg(feature = "profile-spans")]
    if profile.is_some() {
        crate::scope_profile::take_sample();
    }
    let start = Instant::now();
    viewport_frame(
        &mut editor,
        &context,
        vec![button(*cursor.last().unwrap(), false)],
    )?;
    let release_event_to_submit_ns = start.elapsed().as_nanos() as u64;
    #[cfg(feature = "profile-spans")]
    let release_scopes = profile.is_some().then(crate::scope_profile::take_sample);
    assert!(!editor.has_gesture() && editor.session.is_dirty());
    assert_eq!(authored(&editor, PROP), after);
    let released = completed_sample(&mut editor, &context, &device)?;
    let held_updates = if guide_only { 0 } else { cursor.len() - 1 };
    let resubmitted = matches!(
        expected_preview,
        GesturePreview::Resident | GesturePreview::GuideOnly { indexed_move: true }
    );
    assert_eq!(
        released["id"],
        initial["id"].as_u64().unwrap() + held_updates as u64 + u64::from(resubmitted)
    );
    let mut release = json!({
        "event_to_viewport_submit_ns": release_event_to_submit_ns,
    });
    if resubmitted {
        release["viewport_cpu_ns"] = released["viewport_cpu_ns"].clone();
        release["gpu_viewport_ns"] = released["gpu_viewport_ns"].clone();
    }
    #[cfg(feature = "profile-spans")]
    if let Some(scopes) = release_scopes {
        for name in [
            "Complete viewport transform",
            "Commit transform edit",
            "Refresh transform selection",
        ] {
            assert!(scopes.contains_key(name), "missing release scope {name}");
        }
        assert_eq!(
            scopes.contains_key("Editor render preview sample"),
            resubmitted
        );
        if resubmitted {
            assert!(scopes.contains_key("Finish indexed translation"));
            assert!(!scopes.contains_key("Prepare indexed translation"));
        }
        release["cpu_spans_ms"] = json!(scopes);
    }
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, manifest);
    assert!(!editor.session.can_undo());

    let cursor = calibrate_cursor_path(&mut editor, &context, tool)?;
    completed_sample(&mut editor, &context, &device)?;
    press(&mut editor, &context, cursor[0])?;
    viewport_frame(
        &mut editor,
        &context,
        vec![egui::Event::PointerMoved(cursor[1])],
    )?;
    assert!(editor.has_gesture());
    assert!(editor.session.manifest_json()? != manifest);
    let held = completed_sample(&mut editor, &context, &device)?;
    viewport_frame(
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
    assert!(!editor.has_gesture() && !editor.session.can_undo());
    assert_eq!(editor.session.manifest_json()?, manifest);
    let restored = completed_sample(&mut editor, &context, &device)?;
    assert_eq!(
        restored["id"],
        held["id"].as_u64().unwrap() + u64::from(!guide_only)
    );
    viewport_frame(
        &mut editor,
        &context,
        vec![
            button(cursor[1], false),
            egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    )?;

    if expected_preview == GesturePreview::IndexedDeformation {
        let cursor = calibrate_cursor_path(&mut editor, &context, tool)?;
        completed_sample(&mut editor, &context, &device)?;
        press(&mut editor, &context, cursor[0])?;
        viewport_frame(
            &mut editor,
            &context,
            vec![egui::Event::PointerMoved(cursor[1])],
        )?;
        let held_pose = authored(&editor, PROP);
        let held_sample = completed_sample(&mut editor, &context, &device)?;
        viewport_frame(
            &mut editor,
            &context,
            vec![
                egui::Event::PointerMoved(cursor[3]),
                button(cursor[3], false),
            ],
        )?;
        let final_sample = completed_sample(&mut editor, &context, &device)?;
        assert_eq!(final_sample["id"], held_sample["id"].as_u64().unwrap() + 1);
        assert_ne!(authored(&editor, PROP), held_pose);
        assert!(!editor.has_gesture() && editor.viewport_tools.pending_indexed_update.is_none());
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(editor.session.manifest_json()?, manifest);
        assert!(!editor.session.can_undo());
    }

    println!(
        "VILLAGE_VIEWPORT_DRAG_V1 {}",
        json!({
            "tool": tool,
            "guide_only": guide_only,
            "warmup": WARMUP,
            "adapter": resources["adapter"],
            "width": resources["viewport_width"],
            "height": resources["viewport_height"],
            "anti_aliasing": resources["anti_aliasing"],
            "initial_submission": initial["submission"],
            "frames": frames,
            "release": release,
        })
    );
    Ok(())
}

fn held_drag(
    editor: &mut Editor,
    context: &egui::Context,
    device: &wgpu::Device,
    cursor: &[egui::Pos2],
    initial: &Value,
    expected_preview: GesturePreview,
    #[cfg(feature = "profile-spans")] profile: bool,
) -> Result<Vec<Value>> {
    let mut previous = authored(editor, PROP);
    let guide_only = expected_preview.is_guide_only();
    press(editor, context, cursor[0])?;
    let mut results = Vec::with_capacity(SAMPLES);
    for (frame, &point) in cursor[1..].iter().enumerate() {
        #[cfg(feature = "profile-spans")]
        if profile {
            crate::scope_profile::take_sample();
        }
        let input = vec![egui::Event::PointerMoved(point)];
        let start = Instant::now();
        viewport_frame(editor, context, input)?;
        let event_to_viewport_submit_ns = start.elapsed().as_nanos() as u64;
        #[cfg(feature = "profile-spans")]
        let scopes = profile.then(crate::scope_profile::take_sample);
        #[cfg(feature = "profile-spans")]
        if frame == 0
            && matches!(
                expected_preview,
                GesturePreview::Resident | GesturePreview::GuideOnly { indexed_move: true }
            )
            && let Some(scopes) = &scopes
        {
            assert!(scopes.contains_key("Prepare indexed translation"));
            println!(
                "VILLAGE_MOVE_START_V1 {}",
                json!({
                    "guide_only": guide_only,
                    "callback_ns": event_to_viewport_submit_ns,
                    "prepare_ms": scopes["Prepare indexed translation"],
                })
            );
        }
        let preview = editor
            .viewport_tools
            .gesture
            .as_ref()
            .map(|gesture| gesture.preview);
        ensure!(
            preview == Some(expected_preview),
            "{} step {frame} did not enter full-quality drag from {:?} to {point:?}; selected={:?}, status={}, pointer={:?}, egui_drag_started={:?}, egui_dragged={:?}",
            editor.transform_settings().tool.label(),
            cursor[0],
            editor.entities.selected(),
            editor.status,
            context.input(|i| (
                i.pointer.press_origin(),
                i.pointer.primary_down(),
                i.pointer.is_decidedly_dragging()
            )),
            context.drag_started_id(),
            context
                .dragged_id()
                .and_then(|id| context.read_response(id))
                .map(|response| response.rect),
        );
        assert!(!editor.session.is_dirty());
        let transform = authored(editor, PROP);
        assert_ne!(transform, previous);
        previous = transform;
        let sample = if guide_only {
            assert!(!editor.preview_pending && editor.restart_preview.is_none());
            Value::Null
        } else {
            let sample = completed_sample(editor, context, device)?;
            assert_eq!(
                sample["id"],
                initial["id"].as_u64().unwrap() + frame as u64 + 1
            );
            sample
        };
        if frame >= WARMUP {
            results.push(json!({
                "event_to_viewport_submit_ns": event_to_viewport_submit_ns,
                "viewport_cpu_ns": sample["viewport_cpu_ns"],
                "gpu_viewport_ns": sample["gpu_viewport_ns"],
            }));
            #[cfg(feature = "profile-spans")]
            if let Some(scopes) = scopes {
                assert!(scopes.contains_key("Preview transform edit"));
                assert_eq!(
                    scopes.contains_key("Editor render preview sample"),
                    !guide_only
                );
                assert_eq!(
                    scopes.contains_key("Editor rebuild preview scene"),
                    expected_preview == GesturePreview::Rebuild
                );
                assert_eq!(
                    scopes.contains_key("Update indexed translation"),
                    expected_preview == GesturePreview::Resident
                );
                assert_eq!(
                    scopes.contains_key("Update indexed deformation"),
                    expected_preview == GesturePreview::IndexedDeformation
                );
                assert!(!scopes.contains_key("Build scene world"));
                results.last_mut().unwrap()["cpu_spans_ms"] = json!(scopes);
            }
        }
    }
    Ok(results)
}

fn viewport_frame(
    editor: &mut Editor,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> Result<egui::FullOutput> {
    let input = egui::RawInput {
        focused: true,
        events,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1120., 760.),
        )),
        ..Default::default()
    };
    let output = context.run_ui(input, |ui| editor.viewport(ui));
    ensure!(
        editor.preview_ready && editor.error.is_none(),
        "{:?}",
        editor.error
    );
    Ok(output)
}

fn press(editor: &mut Editor, context: &egui::Context, point: egui::Pos2) -> Result<()> {
    let hover = viewport_frame(editor, context, vec![egui::Event::PointerMoved(point)])?;
    ensure!(
        hover.platform_output.cursor_icon == egui::CursorIcon::Grab,
        "{} grab target is unavailable at {point:?}",
        editor.transform_settings().tool.label()
    );
    viewport_frame(editor, context, vec![button(point, true)])?;
    Ok(())
}

fn calibrate_cursor_path(
    editor: &mut Editor,
    context: &egui::Context,
    tool: TransformTool,
) -> Result<Vec<egui::Pos2>> {
    let mut output = viewport_frame(editor, context, Vec::new())?;
    // Hover can settle the viewport layout after the first image is painted.
    for _ in 0..4 {
        let path = cursor_path(editor, &output, tool)?;
        output = viewport_frame(editor, context, vec![egui::Event::PointerMoved(path[0])])?;
        if output.platform_output.cursor_icon == egui::CursorIcon::Grab {
            let current = cursor_path(editor, &output, tool)?;
            if current[0].distance(path[0]) < 0.5 {
                return Ok(current);
            }
        }
    }
    anyhow::bail!("{} handle did not settle", tool.label())
}

fn cursor_path(
    editor: &Editor,
    output: &egui::FullOutput,
    tool: TransformTool,
) -> Result<Vec<egui::Pos2>> {
    let preview = editor.preview.as_ref().context("missing Village preview")?;
    let texture = preview.texture_id();
    let rect = output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) if rect.fill_texture_id() == texture => Some(rect.rect),
            _ => None,
        })
        .context("missing viewport image")?;
    let frame = Preview::authored_pick_frame(preview).context("missing viewport projection")?;
    let view = gizmo::View::new(rect, frame.view().clip_from_world());
    let target = &editor
        .viewport_tools
        .target
        .as_ref()
        .context("missing transform target")?
        .authored;
    let overlay = view
        .overlay(target.pivot, target.gizmo_basis(), tool)
        .context("missing transform gizmo")?;
    let steps = 1 + WARMUP + SAMPLES;
    let points: Vec<_> = match tool {
        TransformTool::Rotate => {
            let ring = overlay
                .ring_path(1)
                .context("Y rotation handle unavailable")?;
            let first = (1..=ring.len() - (steps - 1))
                .find(|&index| ring[index].distance(ring[0]) >= 12.0)
                .context("no stable first rotation step")?;
            std::iter::once(ring[0])
                .chain(ring[first..first + steps - 1].iter().copied())
                .collect()
        }
        TransformTool::Move | TransformTool::Scale => {
            let (tip, axis) = overlay
                .axis_target(0)
                .context("X-axis handle unavailable")?;
            let start = tip - axis * 0.1;
            std::iter::once(start)
                .chain((0..steps - 1).map(|step| start + axis.normalized() * (12.0 + step as f32)))
                .collect()
        }
        _ => unreachable!("Village transform replay"),
    };
    ensure!(
        points.iter().all(|&point| rect.contains(point)),
        "path leaves the viewport"
    );
    Ok(points)
}
