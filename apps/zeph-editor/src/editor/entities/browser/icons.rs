use eframe::egui::{self, Pos2, Rect, Stroke, StrokeKind, vec2};
use zeph_render::{Entity, EntityVisual, Scene};

use crate::editor::theme;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EntityKind {
    Group,
    Cube,
    Mesh,
    Skinned,
    Sprite,
    Camera,
    Light,
    Collider,
    Trigger,
}

impl EntityKind {
    pub(super) fn of(
        entity: &Entity,
        visual: Option<&EntityVisual>,
        scene: Option<&Scene>,
        character_collider: Option<bool>,
    ) -> Self {
        let id = entity.id.as_str();
        if scene.is_some_and(|scene| {
            scene
                .cameras
                .views
                .iter()
                .any(|camera| camera.attached_to.as_deref() == Some(id))
        }) {
            return Self::Camera;
        }
        if scene.and_then(Scene::local_lights).is_some_and(|lights| {
            lights
                .iter()
                .any(|light| light.attached_to.as_deref() == Some(id))
        }) {
            return Self::Light;
        }
        let collider_2d = entity.components.collider_2d();
        if character_collider == Some(true)
            || collider_2d.is_some_and(|collider| collider.sensor)
            || entity.components.box_trigger_3d().is_some()
            || entity.components.bone_trigger_3d().is_some()
        {
            return Self::Trigger;
        }
        if character_collider.is_some()
            || collider_2d.is_some()
            || entity.components.has_box_collider_3d()
        {
            return Self::Collider;
        }
        match visual {
            None => Self::Group,
            Some(EntityVisual::Cube) => Self::Cube,
            Some(EntityVisual::Mesh { .. }) => Self::Mesh,
            Some(EntityVisual::Skinned { .. }) => Self::Skinned,
            Some(EntityVisual::Sprite { .. }) => Self::Sprite,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Group => "Group",
            Self::Cube => "Cube",
            Self::Mesh => "Mesh",
            Self::Skinned => "Skinned mesh",
            Self::Sprite => "Sprite",
            Self::Camera => "Camera",
            Self::Light => "Light",
            Self::Collider => "Collider",
            Self::Trigger => "Trigger",
        }
    }

    pub(super) fn paint(self, ui: &egui::Ui, center: Pos2, linked: bool, overridden: bool) {
        let painter = ui.painter();
        let color = ui.visuals().weak_text_color();
        let stroke = Stroke::new(1.05, color);
        let point = |x, y| center + vec2(x, y);
        let line = |x1, y1, x2, y2| {
            painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
        };
        let outline = |coordinates: &[(f32, f32)]| {
            painter.add(egui::Shape::closed_line(
                coordinates.iter().map(|&(x, y)| point(x, y)).collect(),
                stroke,
            ));
        };
        let frame = |left, top, right, bottom| {
            painter.rect_stroke(
                Rect::from_min_max(point(left, top), point(right, bottom)),
                1.0,
                stroke,
                StrokeKind::Inside,
            );
        };
        match self {
            Self::Group => {
                line(0.0, -1.6, 0.0, 0.5);
                line(-4.3, 0.5, 4.3, 0.5);
                for x in [-4.3, 4.3] {
                    line(x, 0.5, x, 2.8);
                    painter.circle_stroke(point(x, 4.2), 1.4, stroke);
                }
                painter.circle_stroke(point(0.0, -3.4), 1.8, stroke);
            }
            Self::Cube | Self::Mesh | Self::Skinned => {
                outline(&[
                    (0.0, -5.7),
                    (5.0, -2.7),
                    (5.0, 3.0),
                    (0.0, 5.8),
                    (-5.0, 3.0),
                    (-5.0, -2.7),
                ]);
                line(-5.0, -2.7, 0.0, 0.0);
                line(0.0, 0.0, 5.0, -2.7);
                line(0.0, 0.0, 0.0, 5.8);
            }
            Self::Sprite => {
                outline(&[(-5.7, 1.0), (-2.0, -5.0), (5.5, -4.0), (2.0, 2.0)]);
                line(-5.7, 4.1, 2.0, 5.2);
                line(2.0, 5.2, 5.5, -0.8);
                painter.circle_filled(point(-0.2, -1.6), 1.15, color);
            }
            Self::Camera => {
                frame(-6.0, -3.8, 1.7, 3.8);
                outline(&[(1.7, -1.5), (6.0, -4.0), (6.0, 4.0), (1.7, 1.5)]);
            }
            Self::Light => {
                painter.circle_stroke(center, 2.5, stroke);
                for (x, y) in [
                    (1.0, 0.0),
                    (-1.0, 0.0),
                    (0.0, 1.0),
                    (0.0, -1.0),
                    (0.7, 0.7),
                    (-0.7, -0.7),
                    (0.7, -0.7),
                    (-0.7, 0.7),
                ] {
                    line(x * 3.9, y * 3.9, x * 5.8, y * 5.8);
                }
            }
            Self::Collider => {
                frame(-5.0, -5.0, 5.0, 5.0);
                frame(-2.5, -2.5, 2.5, 2.5);
            }
            Self::Trigger => {
                outline(&[(0.0, -5.8), (5.8, 0.0), (0.0, 5.8), (-5.8, 0.0)]);
                painter.circle_filled(center, 1.2, color);
            }
        }
        if linked {
            let accent = theme::accent(ui);
            painter.circle_stroke(point(5.5, 4.5), 1.7, Stroke::new(1.0, accent));
            if overridden {
                painter.circle_filled(point(5.5, 4.5), 1.2, accent);
            }
        }
    }
}
