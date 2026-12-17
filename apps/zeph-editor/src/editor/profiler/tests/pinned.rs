use super::*;
use eframe::egui;

#[test]
fn pin_survives_rollover_and_late_gpu_data_without_mixing_history() -> anyhow::Result<()> {
    let mut profiler = Profiler::default();
    profiler.set_active(true);
    let id = profiler.next_id();
    let plan = zeph_rhi::raster_plan(false, false, zeph_rhi::FrameOutput::Color);
    profiler.record(Sample {
        id,
        tick: 17,
        scene: "courtyard".into(),
        viewport_cpu_ns: 150,
        gpu_viewport_ns: None,
        submission: Submission {
            gpu_sampled: true,
            visibility_candidates: Some(5),
            gpu_visibility_sampled: true,
            ..Submission::default()
        },
        graph: Some(plan.graph()),
    });
    profiler.pin_sample(id);
    for _ in 0..SAMPLE_CAPACITY {
        record(&mut profiler, 100, true);
    }
    assert!(profiler.samples.iter().all(|s| s.id != id));
    assert_eq!(profiler.displayed_sample().unwrap().tick, 17);
    assert_eq!(
        profiler.inspect_render_graph(Some(id))?["scene"],
        "courtyard"
    );
    assert!(profiler.inspect_render_graph(None)?.is_null());
    profiler.apply_gpu(id, f64::NAN);
    profiler.apply_gpu_visibility(id, 6);
    let selected = profiler.displayed_sample().unwrap();
    assert_eq!(selected.gpu_viewport_ns, None);
    assert_eq!(selected.submission.gpu_visible_instances, None);
    profiler.apply_gpu(id, 155.0);
    profiler.apply_gpu(id, 500.0);
    profiler.apply_gpu_visibility(id, 0);
    profiler.apply_gpu_visibility(id, 5);
    let snapshot = inspect(&profiler, 0);
    let pinned = &snapshot["pinned_sample"];
    assert_eq!(pinned["id"], id);
    assert_eq!(pinned["gpu_viewport_ns"], 155.0);
    assert_eq!(pinned["submission"]["gpu_visible_instances"], 0);
    assert_eq!(snapshot["sample_count"], SAMPLE_CAPACITY);
    assert!(snapshot["samples"].as_array().unwrap().is_empty());
    assert!(profiler.summary().gpu_viewport_ns.is_none());
    profiler.clear_samples();
    profiler.apply_gpu(id, 22.0);
    assert!(profiler.displayed_sample().is_none());
    assert!(profiler.inspect_render_graph(Some(id))?.is_null());
    assert!(inspect(&profiler, 1)["pinned_sample"].is_null());
    Ok(())
}

#[test]
fn peak_pin_ignores_missing_gpu_results_and_breaks_ties_by_recency() {
    let mut profiler = Profiler::default();
    profiler.set_active(true);
    let a = record(&mut profiler, 9, true);
    let b = record(&mut profiler, 10, true);
    let c = record(&mut profiler, 10, false);
    assert_eq!(profiler.peak_cpu(), Some(c));
    assert_eq!(profiler.peak_gpu(), None);
    profiler.apply_gpu(a, 0.0);
    profiler.apply_gpu(c, 1e6);
    assert_eq!(profiler.peak_gpu(), Some(a));
    profiler.pin_sample(b);
    profiler.apply_gpu(b, 0.0);
    assert_eq!(profiler.peak_gpu(), Some(b));
    assert_eq!(
        profiler.displayed_sample().unwrap().gpu_viewport_ns,
        Some(0.0)
    );
    assert_eq!(
        profiler.summary().gpu_viewport_ns.as_ref().unwrap().count,
        2
    );
}

#[test]
fn peak_buttons_hold_the_submission_and_follow_latest_releases_it() {
    let mut p = Profiler::default();
    p.set_active(true);
    let older = record(&mut p, 2_000_000, true);
    let newer = record(&mut p, 500_000, true);
    p.apply_gpu(older, 1000.0);
    p.apply_gpu(newer, 1500.0);
    let ctx = egui::Context::default();
    let frame = |p: &mut Profiler, events| {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                p.frame_controls(ui);
            },
        )
    };
    let click = |p: &mut Profiler, label: &str| {
        let out = frame(p, Vec::new());
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Cannot locate {label}"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = frame(
            p,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        );
    };
    click(&mut p, "Pin peak CPU");
    assert_eq!(p.displayed_sample().unwrap().id, older);
    click(&mut p, "Pin peak GPU");
    assert_eq!(p.pinned.as_ref().unwrap().id, newer);
    let latest = record(&mut p, 700_000, false);
    assert_eq!(p.displayed_sample().unwrap().id, newer);
    click(&mut p, "Follow latest");
    assert!(p.pinned.is_none());
    assert_eq!(p.displayed_sample().unwrap().id, latest);
}

#[test]
fn a_new_sample_between_press_and_release_does_not_change_the_selection() {
    let mut p = Profiler::default();
    p.set_active(true);
    let first = record(&mut p, 1000, false);
    let ctx = egui::Context::default();
    let frame = |p: &mut Profiler, events| {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                p.show_samples(ui, egui::ScrollArea::vertical());
            },
        )
    };
    let out = frame(&mut p, Vec::new());
    let pos = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with(&format!("#{first} ")) => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("sample row");
    let button = |pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = frame(&mut p, vec![egui::Event::PointerMoved(pos), button(true)]);
    record(&mut p, 4000, false);
    let _ = frame(&mut p, vec![button(false)]);
    assert_eq!(p.pinned.as_deref().unwrap().id, first);
}
