use std::{path::Path, time::Instant};

use anyhow::{Context, Result};
use eframe::egui;
use serde::Serialize;
use zeph_render::EntityScene;

use super::{
    assets::AssetBrowser,
    entities::{EntityEditor, HierarchyAction},
};

mod allocation;

const WARMUP: usize = 24;
const SAMPLES: usize = 96;
const ROW_LIMIT: usize = 32;
const FIXTURE_SCENE: &str = "scale-hierarchy";
const SEARCH: &str = "inspection-marker";
const WHEEL_POSITION: egui::Pos2 = egui::pos2(230.0, 350.0);

enum Panel {
    Hierarchy(Box<(EntityEditor, EntityScene)>),
    Assets(Box<AssetBrowser>),
}

impl Panel {
    fn name(&self) -> &'static str {
        match self {
            Self::Hierarchy(_) => "hierarchy",
            Self::Assets(_) => "assets",
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| match self {
            Self::Hierarchy(fixture) => {
                let (editor, scene) = fixture.as_mut();
                assert!(matches!(
                    editor.browser(ui, FIXTURE_SCENE, scene, Default::default()),
                    Some(HierarchyAction::SelectionChanged) | None
                ));
            }
            Self::Assets(browser) => browser.show(ui),
        });
    }

    fn stats(&self) -> (usize, usize, usize) {
        match self {
            Self::Hierarchy(fixture) => fixture.0.scale_stats(),
            Self::Assets(browser) => browser.scale_stats(),
        }
    }

    fn set_filter(&mut self, query: &str) -> Result<()> {
        match self {
            Self::Hierarchy(fixture) => fixture.0.set_filter(query.into()),
            Self::Assets(browser) => browser.set_filter(query.into(), None)?,
        }
        Ok(())
    }
}

struct Harness {
    context: egui::Context,
    panel: Panel,
    tick: u32,
    max_rows: usize,
}

impl Harness {
    fn new(panel: Panel) -> Self {
        Self {
            panel,
            context: egui::Context::default(),
            tick: 0,
            max_rows: 0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.tick += 1;
        let output = self.context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(460.0, 480.0),
                )),
                time: Some(f64::from(self.tick) / 120.0),
                predicted_dt: 1.0 / 120.0,
                focused: true,
                events,
                ..Default::default()
            },
            |ui| self.panel.draw(ui),
        );
        self.max_rows = self.max_rows.max(self.panel.stats().1);
        output
    }

    fn paint(&mut self, events: Vec<egui::Event>) {
        let output = self.frame(events);
        assert!(
            self.panel.stats().1 <= ROW_LIMIT,
            "{:?}",
            self.panel.stats()
        );
        std::hint::black_box(
            self.context
                .tessellate(output.shapes, output.pixels_per_point),
        );
    }

    fn point(&mut self, label: &str) -> Result<egui::Pos2> {
        self.frame(Vec::new())
            .shapes
            .iter()
            .find_map(|clipped| place(&clipped.shape, label))
            .with_context(|| format!("visible widget {label:?}"))
    }

    fn press(&mut self, point: egui::Pos2) {
        self.paint(vec![egui::Event::PointerMoved(point), button(point, true)]);
    }

    fn release(&mut self, point: egui::Pos2) {
        self.paint(vec![button(point, false)]);
        self.paint(Vec::new());
    }
}

fn place(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.pos + text.galley.rect.center().to_vec2())
        }
        egui::Shape::Vec(children) => children.iter().find_map(|shape| place(shape, label)),
        _ => None,
    }
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    }
}

fn wheel(points: f32) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(WHEEL_POSITION),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, points),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[derive(Serialize)]
struct Measurements {
    ns: Vec<u64>,
    allocations: Vec<u64>,
    allocated_bytes: Vec<u64>,
    net_bytes: Vec<i64>,
}

fn trace(
    harness: &mut Harness,
    count: usize,
    operation: &str,
    mut prepare: impl FnMut(&mut Harness, usize) -> Result<()>,
    mut run: impl FnMut(&mut Harness, usize) -> Result<()>,
) -> Result<()> {
    let mut measured = Measurements {
        ns: Vec::with_capacity(SAMPLES),
        allocations: Vec::with_capacity(SAMPLES),
        allocated_bytes: Vec::with_capacity(SAMPLES),
        net_bytes: Vec::with_capacity(SAMPLES),
    };
    for frame in 0..WARMUP + SAMPLES {
        prepare(harness, frame)?;
        let start = Instant::now();
        run(harness, frame)?;
        if frame >= WARMUP {
            measured.ns.push(start.elapsed().as_nanos() as u64);
        }
    }
    for frame in 0..SAMPLES {
        let (prepared, before) = allocation::measure(|| prepare(harness, frame));
        prepared?;
        let (result, alloc) = allocation::measure(|| run(harness, frame));
        result?;
        measured.allocations.push(alloc.calls);
        measured.allocated_bytes.push(alloc.allocated_bytes);
        measured.net_bytes.push(before.net_bytes + alloc.net_bytes);
    }
    println!(
        "EDITOR_SCALE_V1 {}",
        serde_json::json!({
            "panel": harness.panel.name(), "rows": count, "operation": operation,
            "warmup": WARMUP, "samples": measured
        })
    );
    Ok(())
}

fn measure_panel(mut harness: Harness, count: usize) -> Result<()> {
    let panel = harness.panel.name();
    let first_label = if panel == "hierarchy" {
        "Workshop 0"
    } else {
        "g00000"
    };
    let initial = harness.frame(Vec::new());
    assert_eq!(harness.panel.stats().0, count);
    assert!(harness.panel.stats().1 <= ROW_LIMIT);
    assert!(initial.shapes.len() < 220);
    let stable = harness.panel.stats().2;
    trace(
        &mut harness,
        count,
        "forced_idle",
        |_, _| Ok(()),
        |harness, _| {
            harness.paint(Vec::new());
            assert_eq!(harness.panel.stats().2, stable);
            Ok(())
        },
    )?;

    harness.point(first_label)?;
    harness.paint(vec![egui::Event::PointerMoved(WHEEL_POSITION)]);
    harness.paint(wheel(-(count as f32 * 12.0)));
    for _ in 0..30 {
        harness.paint(Vec::new());
    }
    assert!(
        harness.point(first_label).is_err(),
        "{panel} did not scroll"
    );
    trace(
        &mut harness,
        count,
        "scroll",
        |_, _| Ok(()),
        |harness, frame| {
            harness.paint(wheel(if frame % 2 == 0 { -124.0 } else { 124.0 }));
            assert_eq!(harness.panel.stats().2, stable);
            Ok(())
        },
    )?;

    trace(
        &mut harness,
        count,
        "filter",
        |_, _| Ok(()),
        |harness, frame| {
            let query = if frame % 2 == 0 { SEARCH } else { "" };
            harness.panel.set_filter(query)?;
            harness.paint(Vec::new());
            if query.is_empty() {
                assert_eq!(harness.panel.stats().0, count);
            } else {
                let matched = if panel == "hierarchy" {
                    count / 2500 * 3
                } else {
                    count / 50
                };
                assert_eq!(harness.panel.stats().0, matched);
            }
            Ok(())
        },
    )?;
    for _ in 0..30 {
        harness.paint(wheel(count as f32 * 30.0));
    }
    if panel == "hierarchy" {
        let positions = [
            harness.point("Workshop 0")?,
            harness.point("Workstation 1")?,
        ];
        trace(
            &mut harness,
            count,
            "pointer_select",
            |harness, frame| {
                harness.press(positions[frame % 2]);
                Ok(())
            },
            |harness, frame| {
                harness.release(positions[frame % 2]);
                let Panel::Hierarchy(fixture) = &harness.panel else {
                    unreachable!()
                };
                assert_eq!(
                    fixture.0.selected(),
                    Some(if frame % 2 == 0 {
                        "scale-entity-000000"
                    } else {
                        "scale-entity-000001"
                    })
                );
                assert!(fixture.0.scale_stats().1 <= ROW_LIMIT);
                Ok(())
            },
        )?;
        trace(
            &mut harness,
            count,
            "disclosure",
            |_, _| Ok(()),
            |harness, frame| {
                let expand = frame % 2 == 1;
                let Panel::Hierarchy(fixture) = &mut harness.panel else {
                    unreachable!()
                };
                assert!(fixture.0.set_expanded("scale-entity-000000", expand));
                harness.paint(Vec::new());
                assert_eq!(
                    harness.panel.stats().0,
                    if expand { count } else { count - 99 }
                );
                Ok(())
            },
        )?;
    } else {
        harness.panel.set_filter(SEARCH)?;
        measure_asset_selection(&mut harness, count)?;
    }
    let asset_bytes = match &harness.panel {
        Panel::Assets(browser) => Some(browser.scale_stats().2),
        Panel::Hierarchy(_) => None,
    };
    println!(
        "EDITOR_SCALE_V1 {}",
        serde_json::json!({
            "panel": panel, "rows": count, "operation": "fixture",
            "max_rows_drawn": harness.max_rows, "index_retained_bytes_estimate": asset_bytes
        })
    );
    Ok(())
}

fn measure_asset_selection(harness: &mut Harness, count: usize) -> Result<()> {
    use std::cell::Cell;

    let labels = ["inspection-marker-00000", "inspection-marker-00010"];
    let paths = [
        Path::new("assets/mesh/inspection-marker-00000.zasset"),
        Path::new("assets/mesh/inspection-marker-00010.zasset"),
    ];
    let point = Cell::new(egui::Pos2::ZERO);
    trace(
        harness,
        count,
        "pointer_select",
        |harness, frame| {
            let position = harness.point(labels[frame % 2])?;
            point.set(position);
            harness.press(position);
            Ok(())
        },
        |harness, frame| {
            harness.release(point.get());
            let Panel::Assets(browser) = &harness.panel else {
                unreachable!()
            };
            assert_eq!(browser.scale_selected(), Some(paths[frame % 2]));
            assert!(!browser.is_busy());
            Ok(())
        },
    )
}

#[test]
#[ignore = "release editor workbench measurements"]
fn workbench_scale_trace() -> Result<()> {
    for count in [10_000, 100_000] {
        measure_panel(
            Harness::new(Panel::Hierarchy(Box::new(EntityEditor::scale_fixture(
                count,
            )))),
            count,
        )?;
        measure_panel(
            Harness::new(Panel::Assets(Box::new(AssetBrowser::scale_fixture(count)?))),
            count,
        )?;
    }
    Ok(())
}
