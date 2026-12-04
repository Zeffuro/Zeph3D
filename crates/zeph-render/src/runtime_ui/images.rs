use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    path::Path,
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, CookedAssetDir, Texture};
use zeph_rhi::{AlphaMode, MAX_UI_VERTICES, Vertex};
use zeph_ui::{Document, Image, ImageAlpha, ImageFit, Item, Rect};

use crate::{Project, geometry::QUAD_VERTICES};

mod nine_slice;

pub(crate) fn validate_layouts(
    document: &Document,
    dimensions: impl Fn(&AssetId) -> Option<[u32; 2]>,
) -> Result<()> {
    for node in &document.nodes {
        let Some(image) = node.image.as_deref() else {
            continue;
        };
        let ImageFit::NineSlice(slice) = image.fit else {
            continue;
        };
        let [width, height] = dimensions(&image.texture)
            .with_context(|| format!("nine-slice texture {} was not loaded", image.texture))?;
        let [left, top, right, bottom] = slice.margins.map(u32::from);
        ensure!(
            left + right < width && top + bottom < height,
            "UI widget {} nine-slice margins must leave a center pixel in the {}×{} texture {}",
            node.id,
            width,
            height,
            image.texture
        );
    }
    Ok(())
}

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
        let mut ids = self
            .ui_image_textures()
            .chain(&self.item_icon_textures)
            .peekable();
        if ids.peek().is_some() {
            let images = self
                .read_ui_image_textures(&CookedAssetDir::open(&directory.join("assets"))?, ids)?;
            self.validate_ui_image_layouts(&images)?;
        }
        Ok(())
    }

    pub(crate) fn validate_ui_image_layouts(
        &self,
        images: &HashMap<AssetId, Texture>,
    ) -> Result<()> {
        for id in self.runtime_ui_asset_ids() {
            if let Some(document) = self.runtime_ui(id) {
                validate_layouts(document, |id| images.get(id).map(Texture::dimensions))
                    .with_context(|| format!("runtime UI document {id}"))?;
            }
        }
        Ok(())
    }
}

pub(super) struct Paint {
    dimensions: BTreeMap<AssetId, [u32; 2]>,
    item_icons: Vec<(AssetId, [u32; 2])>,
    icon_slots: HashMap<String, usize>,
    vertices: Vec<Vertex>,
    nodes: Vec<QuadTexture>,
    blended: bool,
}

#[derive(Clone, Copy)]
enum QuadTexture {
    Image(usize),
    Typeface(usize),
    ItemIcon(usize),
}

#[derive(Clone, Copy)]
pub(crate) struct Draws<'a> {
    document: &'a Document,
    nodes: &'a [QuadTexture],
    item_icons: &'a [(AssetId, [u32; 2])],
    pub blended: bool,
}

impl<'a> Draws<'a> {
    pub fn len(self) -> usize {
        self.nodes.len()
    }

    pub fn texture(&self, quad: usize) -> &'a AssetId {
        match self.nodes[quad] {
            QuadTexture::Image(index) => {
                &self.document.nodes[index]
                    .image
                    .as_ref()
                    .expect("painted image")
                    .texture
            }
            QuadTexture::Typeface(index) => self.document.nodes[index]
                .typeface
                .as_ref()
                .expect("painted typeface"),
            QuadTexture::ItemIcon(index) => &self.item_icons[index].0,
        }
    }

    pub fn is_typeface(&self, quad: usize) -> bool {
        matches!(self.nodes[quad], QuadTexture::Typeface(_))
    }

    pub fn alpha(&self, quad: usize) -> AlphaMode {
        match self.nodes[quad] {
            QuadTexture::Typeface(_) | QuadTexture::ItemIcon(_) => AlphaMode::Blend,
            QuadTexture::Image(index) => match self.document.nodes[index]
                .image
                .as_ref()
                .expect("painted image")
                .alpha
            {
                ImageAlpha::Cutout => AlphaMode::Opaque,
                ImageAlpha::Blend => AlphaMode::Blend,
            },
        }
    }
}

impl Paint {
    pub fn new(
        document: &Document,
        textures: &HashMap<AssetId, Texture>,
        typefaces: &HashMap<AssetId, Arc<super::typefaces::LoadedTypeface>>,
    ) -> Result<Self> {
        let mut dimensions = BTreeMap::new();
        for id in document.image_textures() {
            if !dimensions.contains_key(id) {
                let texture = textures
                    .get(id)
                    .with_context(|| format!("runtime UI image {id} was not loaded"))?;
                dimensions.insert(id.clone(), texture.dimensions());
            }
        }
        validate_layouts(document, |id| dimensions.get(id).copied())?;
        for id in document.typefaces() {
            if let std::collections::btree_map::Entry::Vacant(slot) = dimensions.entry(id.clone()) {
                slot.insert(
                    typefaces
                        .get(id)
                        .with_context(|| format!("UI typeface {id} was not loaded"))?
                        .atlas
                        .dimensions(),
                );
            }
        }
        Ok(Self {
            dimensions,
            item_icons: Vec::new(),
            icon_slots: HashMap::new(),
            vertices: Vec::new(),
            nodes: Vec::new(),
            blended: false,
        })
    }

    pub fn textures(&self) -> impl Iterator<Item = &AssetId> {
        self.dimensions.keys()
    }

    pub fn register_item_icon(&mut self, id: &AssetId, dimensions: [u32; 2]) {
        if !self.icon_slots.contains_key(id.as_str()) {
            self.icon_slots
                .insert(id.to_string(), self.item_icons.len());
            self.item_icons.push((id.clone(), dimensions));
            self.dimensions.insert(id.clone(), dimensions);
        }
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
            item_icons: &self.item_icons,
            blended: self.blended,
        })
    }

    pub fn push_item_icon(
        &mut self,
        id: &str,
        rect: Rect,
        clip: Rect,
        size: [f32; 2],
        depth: f32,
    ) -> Result<()> {
        let Some(&slot) = self.icon_slots.get(id) else {
            return Ok(());
        };
        let dimensions = self.item_icons[slot].1;
        if let Some(vertices) = fitted_quad(rect, clip, size, depth, dimensions, ImageFit::Contain)
        {
            ensure!(
                self.vertices.len() + QUAD_VERTICES <= MAX_UI_VERTICES,
                "runtime UI item icons exceed the vertex submission limit"
            );
            self.nodes.push(QuadTexture::ItemIcon(slot));
            self.vertices.extend(vertices);
            self.blended = true;
        }
        Ok(())
    }

    pub fn push(&mut self, item: &Item, image: &Image, depth: f32, size: [f32; 2], scale: f32) {
        let dimensions = self.dimensions[&image.texture];
        let mut push = |vertices| {
            self.nodes.push(QuadTexture::Image(item.node_index));
            self.vertices.extend(vertices);
            self.blended |= image.alpha == ImageAlpha::Blend;
        };
        if let ImageFit::NineSlice(slice) = image.fit {
            for (area, uv) in nine_slice::patches(slice, item.rect, dimensions, scale) {
                if let Some(vertices) = quad(area, item.clip, size, depth, uv) {
                    push(vertices);
                }
            }
        } else if let Some(vertices) =
            fitted_quad(item.rect, item.clip, size, depth, dimensions, image.fit)
        {
            push(vertices);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Glyph submission uses separate atlas, viewport, clipping and layer inputs"
    )]
    pub fn push_glyph(
        &mut self,
        item: &Item,
        id: &AssetId,
        rect: Rect,
        clip: Rect,
        size: [f32; 2],
        layer: super::text_effects::Layer,
        texels: [[f32; 2]; 2],
    ) -> Result<()> {
        let atlas = self.dimensions[id].map(|size| size as f32);
        let glyph = layer.paint(rect, texels, atlas);
        let [min, max] = glyph.texels.map(|[x, y]| [x / atlas[0], y / atlas[1]]);
        if let Some(mut vertices) = quad(glyph.rect, clip, size, layer.depth, Rect { min, max }) {
            ensure!(
                self.vertices.len() + QUAD_VERTICES <= MAX_UI_VERTICES,
                "runtime UI typeface exceeds the vertex submission limit"
            );
            self.nodes.push(QuadTexture::Typeface(item.node_index));
            glyph.encode(&mut vertices);
            self.vertices.extend(vertices.map(|vertex| Vertex {
                color: layer.color,
                ..vertex
            }));
            self.blended = true;
        }
        Ok(())
    }
}

fn fitted_quad(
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
        ImageFit::Stretch | ImageFit::NineSlice(_) => rect,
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
    quad(
        rect,
        clip,
        size,
        depth,
        Rect {
            min: [0.0; 2],
            max: [1.0; 2],
        },
    )
}

fn quad(
    rect: Rect,
    clip: Rect,
    size: [f32; 2],
    depth: f32,
    uv: Rect,
) -> Option<[Vertex; QUAD_VERTICES]> {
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
                let fraction = ((point[axis] - rect.min[axis]) / rect_size[axis]).clamp(0.0, 1.0);
                uv.min[axis] + fraction * (uv.max[axis] - uv.min[axis])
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
        let render = |fit| fitted_quad(rect, clip, [100.0, 100.0], 0.99, [200, 100], fit).unwrap();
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

    #[test]
    fn nine_slice_corners_hold_size_when_resized_and_keep_clipped_uvs() {
        let slice = zeph_ui::NineSlice {
            margins: [8, 4, 12, 6],
            draw_center: true,
        };
        let min = [10.0, 20.0];
        let normal = Rect {
            min,
            max: [110.0, 70.0],
        };
        let wide = Rect {
            max: [210.0, 70.0],
            ..normal
        };
        let patches = |rect| nine_slice::patches(slice, rect, [40, 20], 1.0).collect::<Vec<_>>();
        let normal = patches(normal);
        let wide = patches(wide);
        assert_eq!(normal.len(), 9);
        assert_eq!(normal[0], wide[0]);
        assert_eq!(normal[0].0.max, [18.0, 24.0]);
        assert_eq!(normal[8].0.size(), wide[8].0.size());
        assert_eq!(wide[8].0.size(), [12.0, 6.0]);
        let clip = Rect {
            min: [14.0, 22.0],
            max: [110.0, 70.0],
        };
        let (area, uv) = normal[0];
        let clipped = quad(area, clip, [220.0, 100.0], 0.99, uv).unwrap();
        assert_eq!(clipped[0].uv, [0.1, 0.1]);
        assert_eq!(clipped[2].uv, [0.2, 0.2]);
    }

    #[test]
    fn nine_slice_squeezes_small_frames_and_omits_center_on_request() {
        let mut slice = zeph_ui::NineSlice {
            margins: [8, 4, 12, 6],
            draw_center: false,
        };
        let rect = Rect {
            min: [0.0; 2],
            max: [10.0, 5.0],
        };
        let patches: Vec<_> = nine_slice::patches(slice, rect, [40, 20], 1.0).collect();
        assert_eq!(patches.len(), 8);
        assert_eq!(patches[0].0.max, [4.0, 2.0]);
        assert_eq!(patches[7].0.min, [4.0, 2.0]);
        assert_eq!(patches[7].0.max, rect.max);
        assert_eq!(
            patches.iter().filter(|(area, _)| !area.is_empty()).count(),
            4
        );
        slice.draw_center = true;
        let larger = Rect {
            max: [100.0; 2],
            ..rect
        };
        let center = nine_slice::patches(slice, larger, [40, 20], 2.0)
            .nth(4)
            .unwrap()
            .0;
        assert_eq!(center.min, [16.0, 8.0]);
        assert_eq!(center.max, [76.0, 88.0]);
    }
}
