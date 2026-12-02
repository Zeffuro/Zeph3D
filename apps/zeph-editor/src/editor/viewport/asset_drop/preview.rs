use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

use anyhow::Result;
use eframe::egui;
use glam::Vec3;
use zeph_render::{AssetPlacementShape, LoadAssetPlacement, ViewportProjection};

use crate::editor::{
    assets::{BrowserKind, DraggedAsset},
    theme,
};

use super::PlacementPoint;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Probe {
    pub rect: egui::Rect,
    pub cursor: [f64; 2],
    pub projection: ViewportProjection,
    pub revision: u64,
    pub tick: u32,
}

#[derive(Default)]
pub(in super::super) struct Guide {
    active: Option<Active>,
    worker: Option<Worker>,
}

struct Active {
    asset: Arc<DraggedAsset>,
    scene: String,
    requested: bool,
    shape: Option<AssetPlacementShape>,
    sample: Option<(Probe, Option<PlacementPoint>)>,
}

struct Worker {
    asset: Arc<DraggedAsset>,
    scene: String,
    result: Receiver<Result<AssetPlacementShape>>,
}

impl Guide {
    pub(super) fn activate(&mut self, asset: &Arc<DraggedAsset>, scene: &str) {
        if self
            .active
            .as_ref()
            .is_none_or(|active| !Arc::ptr_eq(&active.asset, asset) || active.scene != scene)
        {
            self.active = Some(Active {
                asset: asset.clone(),
                scene: scene.into(),
                requested: false,
                shape: None,
                sample: None,
            });
        }
    }

    pub(super) fn clear(&mut self) {
        self.active = None;
    }

    pub(super) fn prepare(
        &mut self,
        ctx: &egui::Context,
        request: impl FnOnce() -> Result<LoadAssetPlacement>,
    ) {
        let Some(active) = &mut self.active else {
            return;
        };
        if let Some(worker) = &self.worker {
            match worker.result.try_recv() {
                Err(TryRecvError::Empty) => return,
                result => {
                    if Arc::ptr_eq(&worker.asset, &active.asset) && worker.scene == active.scene {
                        active.shape = result.ok().and_then(Result::ok);
                        active.requested = true;
                    }
                    self.worker = None;
                }
            }
        }
        if active.requested {
            return;
        }
        active.requested = true;
        let Ok(request) = request() else { return };
        let ctx = ctx.clone();
        let (sender, result) = mpsc::channel();
        if std::thread::Builder::new()
            .name("asset-placement".into())
            .spawn(move || {
                let _ = sender.send(request.load());
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.worker = Some(Worker {
                asset: active.asset.clone(),
                scene: active.scene.clone(),
                result,
            });
        }
    }

    pub(super) fn cached(&self, probe: Probe) -> Option<Option<PlacementPoint>> {
        self.active
            .as_ref()?
            .sample
            .filter(|(previous, _)| *previous == probe)
            .map(|(_, position)| position)
    }

    pub(super) fn remember(&mut self, probe: Probe, position: Option<PlacementPoint>) {
        if let Some(active) = &mut self.active {
            active.sample = Some((probe, position));
        }
    }

    pub(super) fn paint(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        placement: PlacementPoint,
        projection: ViewportProjection,
    ) {
        let Some(active) = &self.active else { return };
        let Some(shape) = &active.shape else { return };
        let painter = ui.painter().with_clip_rect(rect);
        let color = theme::accent(ui);
        let extent = projection.extent();
        let scale = rect.size() / egui::vec2(extent.width as f32, extent.height as f32);
        let mut translation = Vec3::from_array(placement.position);
        if placement.on_ground && active.asset.kind == BrowserKind::Mesh {
            translation.y -= shape.base_y();
        }
        let project = |local: [f32; 3]| {
            let world = translation + Vec3::from_array(local);
            let [x, y] = projection.project(world.to_array())?;
            let point = rect.min + egui::vec2(x as f32, y as f32) * scale;
            (point.x.is_finite() && point.y.is_finite()).then_some(point)
        };
        match shape {
            AssetPlacementShape::Triangles(triangles) => {
                let mut mesh = egui::Mesh::default();
                for triangle in triangles {
                    let [Some(a), Some(b), Some(c)] = triangle.map(project) else {
                        continue;
                    };
                    let base = mesh.vertices.len() as u32;
                    for point in [a, b, c] {
                        mesh.colored_vertex(point, color.gamma_multiply(0.28));
                    }
                    mesh.add_triangle(base, base + 1, base + 2);
                }
                if !mesh.is_empty() {
                    painter.add(egui::Shape::mesh(mesh));
                }
            }
            AssetPlacementShape::Bounds(bounds) => {
                const EDGES: [(usize, usize); 12] = [
                    (0, 1),
                    (0, 2),
                    (0, 4),
                    (1, 3),
                    (1, 5),
                    (2, 3),
                    (2, 6),
                    (3, 7),
                    (4, 5),
                    (4, 6),
                    (5, 7),
                    (6, 7),
                ];
                let corners: [_; 8] = std::array::from_fn(|corner| {
                    project(std::array::from_fn(|axis| {
                        if corner & (1 << axis) == 0 {
                            bounds.min[axis]
                        } else {
                            bounds.max[axis]
                        }
                    }))
                });
                for (a, b) in EDGES {
                    if let (Some(a), Some(b)) = (corners[a], corners[b]) {
                        painter.line_segment([a, b], (1.5, color));
                    }
                }
            }
        }
    }
}
