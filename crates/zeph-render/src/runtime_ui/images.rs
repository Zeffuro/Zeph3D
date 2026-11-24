use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, CookedAssetDir, Texture};
use zeph_rhi::{AlphaMode, Vertex};
use zeph_ui::{Document, Image, ImageAlpha, ImageFit, Rect};

use crate::{Project, geometry::QUAD_VERTICES};

impl Project {
    pub(crate) fn read_ui_image_textures<'a>(
        &self,
        directory: &CookedAssetDir,
        ids: impl Iterator<Item = &'a AssetId>,
    ) -> Result<HashMap<AssetId, Texture>> {
        let mut images = HashMap::new();
        for id in ids {
            if let Entry::Vacant(slot) = images.entry(id.clone()) {
                let texture = directory
                    .load_texture(id)
                    .with_context(|| format!("runtime UI image {id}"))?;
                ensure!(
                    self.textures
                        .get(id)
                        .is_none_or(|loaded| *loaded == texture),
                    "Runtime UI image {id} changed on disk. Reopen the project to load the new texture"
                );
                slot.insert(texture);
            }
        }
        Ok(images)
    }

    pub(crate) fn validate_ui_image_sources(&self, directory: &Path) -> Result<()> {
        let mut ids = self.ui_image_textures().peekable();
        if ids.peek().is_some() {
            self.read_ui_image_textures(&CookedAssetDir::open(&directory.join("assets"))?, ids)?;
        }
        Ok(())
    }
}

pub(super) struct Paint {
    dimensions: BTreeMap<AssetId, [u32; 2]>,
    vertices: Vec<Vertex>,
    nodes: Vec<usize>,
    blended: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Draws<'a> {
    document: &'a Document,
    nodes: &'a [usize],
    pub blended: bool,
}

impl<'a> Draws<'a> {
    pub fn len(self) -> usize {
        self.nodes.len()
    }

    pub fn image(&self, quad: usize) -> &'a Image {
        self.document.nodes[self.nodes[quad]]
            .image
            .as_deref()
            .expect("painted UI image")
    }

    pub fn alpha(&self, quad: usize) -> AlphaMode {
        match self.image(quad).alpha {
            ImageAlpha::Cutout => AlphaMode::Opaque,
            ImageAlpha::Blend => AlphaMode::Blend,
        }
    }
}

impl Paint {
    pub fn new(document: &Document, textures: &HashMap<AssetId, Texture>) -> Result<Self> {
        let mut dimensions = BTreeMap::new();
        for id in document.image_textures() {
            if !dimensions.contains_key(id) {
                let texture = textures
                    .get(id)
                    .with_context(|| format!("runtime UI image {id} was not loaded"))?;
                dimensions.insert(id.clone(), texture.dimensions());
            }
        }
        Ok(Self {
            dimensions,
            vertices: Vec::new(),
            nodes: Vec::new(),
            blended: false,
        })
    }

    pub fn textures(&self) -> impl Iterator<Item = &AssetId> {
        self.dimensions.keys()
    }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.nodes.clear();
        self.blended = false;
    }

    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices
    }

    pub fn draws<'a>(&'a self, document: &'a Document) -> Option<Draws<'a>> {
        (!self.nodes.is_empty()).then_some(Draws {
            document,
            nodes: &self.nodes,
            blended: self.blended,
        })
    }

    pub fn push(
        &mut self,
        node: usize,
        image: &Image,
        rect: Rect,
        clip: Rect,
        depth: f32,
        size: [f32; 2],
    ) {
        let dimensions = self.dimensions[&image.texture];
        if let Some(vertices) = quad(rect, clip, size, depth, dimensions, image.fit) {
            self.nodes.push(node);
            self.vertices.extend(vertices);
            self.blended |= image.alpha == ImageAlpha::Blend;
        }
    }
}

fn quad(
    rect: Rect,
    clip: Rect,
    size: [f32; 2],
    depth: f32,
    dimensions: [u32; 2],
    fit: ImageFit,
) -> Option<[Vertex; QUAD_VERTICES]> {
    let clip = rect.intersect(clip);
    if clip.is_empty() {
        return None;
    }
    let rect = match fit {
        ImageFit::Stretch => rect,
        ImageFit::Contain | ImageFit::Cover => {
            let [width, height] = dimensions.map(|axis| axis as f32);
            let [x, y] = rect.size();
            let scale = if fit == ImageFit::Contain {
                (x / width).min(y / height)
            } else {
                (x / width).max(y / height)
            };
            let min = [
                rect.min[0] + (x - width * scale) * 0.5,
                rect.min[1] + (y - height * scale) * 0.5,
            ];
            Rect {
                min,
                max: [min[0] + width * scale, min[1] + height * scale],
            }
        }
    };
    let visible = clip.intersect(rect);
    if visible.is_empty() {
        return None;
    }
    let [left, top] = visible.min;
    let [right, bottom] = visible.max;
    let corners = [[left, top], [left, bottom], [right, bottom], [right, top]];
    let rect_size = rect.size();
    Some([0, 1, 2, 0, 2, 3].map(|index| {
        let point = corners[index];
        Vertex {
            clip_position: [
                2.0 * point[0] / size[0] - 1.0,
                1.0 - 2.0 * point[1] / size[1],
                depth,
                1.0,
            ],
            uv: std::array::from_fn(|axis| {
                ((point[axis] - rect.min[axis]) / rect_size[axis]).clamp(0.0, 1.0)
            }),
            color: [1.0; 4],
            ..Vertex::default()
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_fit_preserves_uvs_under_parent_clipping() {
        let rect = Rect {
            min: [0.0, 0.0],
            max: [100.0, 100.0],
        };
        let clip = Rect {
            min: [0.0, 50.0],
            ..rect
        };
        let render = |fit| quad(rect, clip, [100.0, 100.0], 0.99, [200, 100], fit).unwrap();
        let contain = render(ImageFit::Contain);
        assert_eq!(contain[0].uv, [0.0, 0.5]);
        assert_eq!(contain[2].clip_position, [1.0, -0.5, 0.99, 1.0]);
        let cover = render(ImageFit::Cover);
        assert_eq!(cover[0].uv, [0.25, 0.5]);
        assert_eq!(cover[2].uv, [0.75, 1.0]);
        let stretch = render(ImageFit::Stretch);
        assert_eq!(stretch[2].uv, [1.0, 1.0]);
        assert_eq!(stretch[2].clip_position, [1.0, -1.0, 0.99, 1.0]);
    }
}
