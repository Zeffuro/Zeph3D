use serde_json::Value;

use super::*;

mod pinned;

#[test]
fn viewport_fps_measures_render_cadence_and_expires_when_idle() {
    let mut profiler = Profiler::default();
    profiler.set_active(true);
    let start = Instant::now();
    profiler.record_viewport_frame(start);
    assert!(profiler.viewport_fps(start).is_none());
    profiler.record_viewport_frame(start + Duration::from_millis(10));
    let last = start + Duration::from_millis(40);
    profiler.record_viewport_frame(last);
    assert_eq!(profiler.viewport_fps(last), Some((50.0, FPS_WINDOW)));
    assert!(profiler.viewport_fps(last + FPS_WINDOW).is_none());
    profiler.record_viewport_frame(last + FPS_WINDOW);
    assert!(profiler.viewport_fps(last + FPS_WINDOW).is_none());
    profiler.set_enabled(false);
    assert!(profiler.frame_times.is_empty());
}

#[test]
fn gpu_memory_snapshot_requires_an_explicit_click_and_clears_with_samples() {
    use std::cell::Cell;

    use eframe::egui;
    use zeph_rhi_wgpu::GpuMemoryReport;

    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(children) => children.iter().find_map(|child| find(child, label)),
            _ => None,
        }
    }
    let position = |output: &egui::FullOutput, label| {
        output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, label))
    };
    let click = |pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    };
    let ctx = egui::Context::default();
    ctx.style_mut_of(egui::Theme::Dark, |style| style.animation_time = 0.0);
    ctx.style_mut_of(egui::Theme::Light, |style| style.animation_time = 0.0);
    let calls = Cell::new(0);
    let resource_reads = Cell::new(0);
    let draw = |profiler: &mut Profiler, events, available: bool| {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                profiler.show(
                    ui,
                    Availability::default(),
                    || {
                        resource_reads.set(resource_reads.get() + 1);
                        None
                    },
                    available.then_some(|| {
                        calls.set(calls.get() + 1);
                        GpuMemorySample {
                            query_cpu_ns: 37,
                            report: GpuMemoryReport {
                                adapter: "test adapter".into(),
                                backend: "test",
                                allocator: None,
                                process_budget: None,
                            },
                        }
                    }),
                    false,
                );
            },
        )
    };
    let mut profiler = Profiler::default();
    let initial = draw(&mut profiler, vec![], true);
    assert_eq!(resource_reads.get(), 0);
    assert!(position(&initial, "GPU memory").is_none());
    let resources = position(&initial, "Resources").unwrap();
    draw(&mut profiler, click(resources), true);
    let panel = draw(&mut profiler, vec![], true);
    assert!(resource_reads.get() > 0);
    let header = position(&panel, "GPU memory").unwrap();
    draw(&mut profiler, click(header), true);
    let panel = draw(&mut profiler, vec![], true);
    assert_eq!(calls.get(), 0);
    let button = position(&panel, "Sample GPU memory").unwrap();
    draw(&mut profiler, click(button), true);
    let sampled = inspect(&profiler, 1);
    assert_eq!(sampled["gpu_memory"]["query_cpu_ns"], 37);
    assert!(sampled["gpu_memory"]["process_budget"].is_null());
    draw(&mut profiler, vec![], true);
    assert_eq!(calls.get(), 1);
    assert_eq!(inspect(&profiler, 1), sampled);
    profiler.clear_samples();
    let panel = draw(&mut profiler, click(button), false);
    assert!(position(&panel, "GPU memory unavailable").is_some());
    assert!(inspect(&profiler, 1)["gpu_memory"].is_null());
    assert_eq!(calls.get(), 1);
}

fn record(profiler: &mut Profiler, cpu_ns: u64, gpu_sampled: bool) -> u64 {
    let id = profiler.next_id();
    profiler.record(Sample {
        id,
        viewport_cpu_ns: cpu_ns,
        gpu_viewport_ns: None,
        tick: 0,
        scene: "cube".into(),
        graph: None,
        submission: Submission {
            gpu_sampled,
            ..Submission::default()
        },
    });
    id
}

#[test]
fn graph_inspection_resolves_only_retained_samples() -> anyhow::Result<()> {
    let mut profiler = Profiler::default();
    profiler.set_active(true);
    let old = record(&mut profiler, 100, false);
    let id = profiler.next_id();
    let plan = zeph_rhi::raster_plan(false, false, zeph_rhi::FrameOutput::Color);
    profiler.record(Sample {
        id,
        tick: 10,
        scene: "cube".into(),
        viewport_cpu_ns: 150,
        gpu_viewport_ns: None,
        submission: Submission::default(),
        graph: Some(plan.graph()),
    });
    let graph = profiler.inspect_render_graph(None)?;
    assert_eq!(graph, profiler.inspect_render_graph(Some(id))?);
    assert_eq!(graph["sample"], id);
    assert_eq!(graph["tick"], 10);
    let output = graph["output"].as_u64().unwrap() as usize;
    assert_eq!(graph["resources"][output]["name"], "color target");
    assert_eq!(graph["passes"].as_array().unwrap().len(), 1);
    assert_eq!(graph["passes"][0]["writes"][0]["resource"], output);
    assert!(profiler.inspect_render_graph(Some(old))?.is_null());
    profiler.clear_samples();
    assert!(profiler.inspect_render_graph(Some(id))?.is_null());
    Ok(())
}

fn inspect(profiler: &Profiler, limit: usize) -> Value {
    serde_json::to_value(profiler.inspect(limit, Availability::default(), None, false)).unwrap()
}

#[test]
fn requested_capture_retains_samples_only_while_active() {
    let mut profiler = Profiler::default();
    assert!(profiler.enabled());
    assert!(!profiler.active());
    record(&mut profiler, 1_000, false);
    assert!(profiler.samples.is_empty());

    profiler.set_active(true);
    assert!(profiler.active());
    for cpu_ns in 1..=SAMPLE_CAPACITY as u64 + 40 {
        record(&mut profiler, cpu_ns, false);
    }

    profiler.set_enabled(false);
    profiler.set_active(true);
    assert!(!profiler.active());
    record(&mut profiler, 1_000, false);
    assert_eq!(profiler.samples.len(), SAMPLE_CAPACITY);
    assert_eq!(profiler.samples.front().unwrap().viewport_cpu_ns, 41);
    let snapshot = inspect(&profiler, 2);
    assert_eq!(snapshot["requested"], false);
    assert_eq!(snapshot["active"], false);
    assert_eq!(snapshot["sample_count"], SAMPLE_CAPACITY);
    assert_eq!(snapshot["samples"].as_array().unwrap().len(), 2);
    assert_eq!(
        snapshot["samples"][1]["viewport_cpu_ns"],
        SAMPLE_CAPACITY + 40
    );
    assert_eq!(snapshot["summary"]["viewport_cpu_ns"]["p50"], 160.0);
    assert_eq!(snapshot["summary"]["viewport_cpu_ns"]["p95"], 268.0);
    assert_eq!(snapshot["summary"]["viewport_cpu_ns"]["p99"], 278.0);
    assert!(snapshot["summary"]["gpu_viewport_ns"].is_null());
    assert!(snapshot["samples"][0]["submission"]["vertices"].is_null());
    assert!(snapshot["resources"].is_null());
}

#[test]
fn gpu_timings_pair_with_submissions_and_clear_invalidates_old_ids() {
    let mut profiler = Profiler::default();
    profiler.set_active(true);
    let first = record(&mut profiler, 100, true);
    let second = record(&mut profiler, 200, false);
    let third = record(&mut profiler, 300, true);
    profiler.note_status("Opened", None);

    assert!(inspect(&profiler, 3)["summary"]["gpu_viewport_ns"].is_null());
    profiler.apply_gpu(third, 73.5);
    profiler.apply_gpu(second, 80.0);
    profiler.apply_gpu(first, f64::NAN);
    profiler.apply_gpu(first, -10.0);
    assert!(inspect(&profiler, 3)["samples"][0]["gpu_viewport_ns"].is_null());
    profiler.apply_gpu(first, 42.0);
    profiler.apply_gpu(first, 101.0);
    let snapshot = inspect(&profiler, 3);
    assert_eq!(snapshot["samples"][0]["gpu_viewport_ns"], 42.0);
    assert!(snapshot["samples"][1]["gpu_viewport_ns"].is_null());
    assert_eq!(snapshot["samples"][2]["gpu_viewport_ns"], 73.5);
    assert_eq!(snapshot["summary"]["gpu_viewport_ns"]["count"], 2);
    assert_eq!(snapshot["summary"]["gpu_viewport_ns"]["p50"], 42.0);

    profiler.clear_samples();
    let fresh = record(&mut profiler, 500, true);
    assert!(fresh > third);
    profiler.apply_gpu(third, 102.0);
    let snapshot = inspect(&profiler, usize::MAX);
    assert_eq!(snapshot["sample_count"], 1);
    assert_eq!(snapshot["log_count"], 1);
    assert!(snapshot["samples"][0]["gpu_viewport_ns"].is_null());
    assert!(snapshot["summary"]["gpu_viewport_ns"].is_null());
}

#[test]
fn gpu_visibility_counts_belong_to_sampled_frames_and_include_zero() {
    let mut profiler = Profiler::default();
    profiler.set_active(true);
    let sampled = record(&mut profiler, 100, false);
    let skipped = record(&mut profiler, 200, false);
    let submission = &mut profiler.samples.front_mut().unwrap().submission;
    submission.gpu_visibility = true;
    submission.gpu_visibility_sampled = true;
    submission.visibility_candidates = Some(3);

    profiler.apply_gpu_visibility(sampled, 4);
    profiler.apply_gpu_visibility(skipped, 1);
    let snapshot = inspect(&profiler, 2);
    assert!(snapshot["samples"][0]["submission"]["gpu_visible_instances"].is_null());
    assert!(snapshot["samples"][1]["submission"]["gpu_visible_instances"].is_null());

    profiler.apply_gpu_visibility(sampled, 0);
    profiler.apply_gpu_visibility(sampled, 2);
    let snapshot = inspect(&profiler, 2);
    assert_eq!(
        snapshot["samples"][0]["submission"]["gpu_visible_instances"],
        0
    );
    assert!(snapshot["samples"][0]["gpu_viewport_ns"].is_null());
    profiler.clear_samples();
    let current = record(&mut profiler, 300, false);
    profiler.apply_gpu_visibility(sampled, 1);
    let snapshot = inspect(&profiler, 1);
    assert_eq!(snapshot["samples"][0]["id"], current);
    assert!(snapshot["samples"][0]["submission"]["gpu_visible_instances"].is_null());
}

#[test]
fn logs_deduplicate_repeated_status_and_errors_and_bound_error_floods() {
    let mut profiler = Profiler::default();
    for _ in 0..10 {
        profiler.note_status("Opening", Some("Retry"));
    }
    profiler.note_status("Opened", Some("Retry"));
    profiler.note_status("Opened", None);
    profiler.note_status("Opened", Some("Retry"));
    let log = inspect(&profiler, 10)["logs"].as_array().unwrap().clone();
    assert_eq!(log.len(), 4);
    assert_eq!(log[0]["level"], "status");
    assert_eq!(log[1]["level"], "error");
    assert_eq!(log[1]["occurrences"], 1);
    assert_eq!(log[2]["message"], "Opened");
    assert_eq!(log[3]["message"], "Retry");

    let prefix = format!("{}💬", "a".repeat(LOG_MESSAGE_BYTES - 1));
    profiler.note_status("Opened", Some(&format!("{prefix} one")));
    profiler.note_status("Opened", Some(&format!("{prefix} one")));
    profiler.note_status("Opened", Some(&format!("{prefix} two")));
    let log = inspect(&profiler, 2);
    assert_eq!(log["log_count"], 6);
    assert_eq!(log["logs"][0]["truncated"], true);
    assert_eq!(
        log["logs"][0]["message"].as_str().unwrap().len(),
        LOG_MESSAGE_BYTES - 1
    );
    assert_eq!(log["logs"][1]["message"], log["logs"][0]["message"]);

    for index in 0..LOG_CAPACITY + 10 {
        profiler.note_status("Opened", Some(&format!("Error {index}")));
    }
    let log = inspect(&profiler, usize::MAX);
    assert_eq!(log["log_count"], LOG_CAPACITY);
    assert_eq!(log["logs"][0]["message"], "Error 10");
    assert_eq!(
        log["logs"][LOG_CAPACITY - 1]["message"],
        format!("Error {}", LOG_CAPACITY + 9)
    );
}

#[test]
fn repeated_command_failures_do_not_change_tracked_editor_status() {
    let mut profiler = Profiler::default();
    profiler.note_status("Opened", Some("Device lost"));
    profiler.note_command_error("No such scene", None);
    profiler.note_command_error("No such scene", None);
    profiler.note_status("Opened", Some("Device lost"));
    let snapshot = inspect(&profiler, usize::MAX);
    assert_eq!(snapshot["log_count"], 3);
    assert_eq!(snapshot["logs"][1]["occurrences"], 1);
    assert_eq!(snapshot["logs"][2]["occurrences"], 2);

    profiler.note_status("Saved", None);
    profiler.note_command_error("No such scene", None);
    let snapshot = inspect(&profiler, usize::MAX);
    assert_eq!(snapshot["log_count"], 5);
    assert_eq!(snapshot["logs"][4]["message"], "No such scene");
    assert_eq!(snapshot["logs"][4]["occurrences"], 1);
}
