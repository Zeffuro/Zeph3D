use zeph_rhi::{UI_TEXT_EFFECT, Vertex};
use zeph_ui::{Rect, TextEffects};

#[derive(Clone, Copy)]
pub(super) struct Layer {
    pub depth: f32,
    pub color: [f32; 4],
    pub offset: [f32; 2],
    pub radius: f32,
    effect: bool,
}

impl Layer {
    pub fn foreground(depth: f32, color: [f32; 4]) -> Self {
        Self {
            depth,
            color,
            offset: [0.0; 2],
            radius: 0.0,
            effect: false,
        }
    }

    pub fn paint(self, rect: Rect, texels: [[f32; 2]; 2], atlas: [f32; 2]) -> Glyph {
        if !self.effect {
            return Glyph {
                rect,
                texels,
                shader: None,
            };
        }
        let radii: [f32; 2] = std::array::from_fn(|axis| {
            self.radius * (texels[1][axis] - texels[0][axis]) / rect.size()[axis]
        });
        Glyph {
            rect: Rect {
                min: std::array::from_fn(|axis| rect.min[axis] + self.offset[axis] - self.radius),
                max: std::array::from_fn(|axis| rect.max[axis] + self.offset[axis] + self.radius),
            },
            texels: [
                std::array::from_fn(|axis| texels[0][axis] - radii[axis]),
                std::array::from_fn(|axis| texels[1][axis] + radii[axis]),
            ],
            shader: Some(Shader {
                bounds: [
                    [texels[0][0] / atlas[0], texels[0][1] / atlas[1]],
                    [texels[1][0] / atlas[0], texels[1][1] / atlas[1]],
                ],
                radii: [radii[0] / atlas[0], radii[1] / atlas[1]],
            }),
        }
    }
}

pub(super) struct Glyph {
    pub rect: Rect,
    pub texels: [[f32; 2]; 2],
    shader: Option<Shader>,
}

struct Shader {
    bounds: [[f32; 2]; 2],
    radii: [f32; 2],
}

impl Glyph {
    pub fn encode(&self, vertices: &mut [Vertex]) {
        if let Some(shader) = &self.shader {
            let [[u0, v0], [u1, v1]] = shader.bounds;
            let [rx, ry] = shader.radii;
            for vertex in vertices {
                vertex.normal_roughness = [u0, v0, u1, v1];
                vertex.view_metallic = [rx, ry, 0.0, UI_TEXT_EFFECT];
            }
        }
    }
}

pub(super) fn layers(
    effects: TextEffects,
    depth: f32,
    step: f32,
    color: [f32; 4],
    scale: f32,
) -> impl Iterator<Item = Layer> {
    let fill = Layer::foreground(depth + step * 0.75, color);
    let shadow = effects
        .shadow
        .filter(|shadow| shadow.color[3] > 0.0)
        .map(|shadow| Layer {
            depth: depth + step * 0.5,
            color: shadow.color,
            offset: shadow.offset.map(|axis| axis * scale),
            effect: true,
            ..fill
        });
    let outline = effects
        .outline
        .filter(|outline| outline.color[3] > 0.0)
        .map(|outline| Layer {
            depth: depth + step * 0.625,
            color: outline.color,
            radius: outline.width * scale,
            effect: true,
            ..fill
        });
    shadow.into_iter().chain(outline).chain([fill])
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_ui::{TextOutline, TextShadow};

    #[test]
    fn outline_expands_raster_bounds_and_preserves_the_atlas_sample_region() {
        let effects = TextEffects {
            outline: Some(TextOutline::default()),
            shadow: Some(TextShadow::default()),
        };
        let passes = layers(effects, 0.99, 0.01, [1.0; 4], 2.0).collect::<Vec<_>>();
        assert_eq!(passes.len(), effects.draw_layers());
        assert!(passes.windows(2).all(|pair| pair[0].depth < pair[1].depth));
        let rect = Rect {
            min: [20.0, 60.0],
            max: [36.0, 68.0],
        };
        let texels = [[8.0, 16.0], [16.0, 24.0]];
        let atlas = [64.0; 2];
        let shadow = passes[0].paint(rect, texels, atlas);
        assert_eq!(shadow.rect.min, [24.0, 64.0]);
        assert_eq!(shadow.texels, texels);
        let outline = passes[1].paint(rect, texels, atlas);
        assert_eq!(outline.rect.min, [18.0, 58.0]);
        assert_eq!(outline.rect.max, [38.0, 70.0]);
        assert_eq!(outline.texels, [[7.0, 14.0], [17.0, 26.0]]);
        let mut vertex = [Vertex::default()];
        outline.encode(&mut vertex);
        assert_eq!(vertex[0].normal_roughness, [0.125, 0.25, 0.25, 0.375]);
        assert_eq!(
            vertex[0].view_metallic,
            [1.0 / 64.0, 2.0 / 64.0, 0.0, UI_TEXT_EFFECT]
        );
    }
}
