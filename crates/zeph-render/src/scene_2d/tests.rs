use std::{path::Path, time::Duration};

use serde_json::{Value, json};

use super::*;
use crate::{Geometry, Project, SceneRenderer};

const SHOWCASE: &str = include_str!("../../../../projects/showcase/project.json");
const SHOWCASE_EXTENT: Extent = Extent {
    width: 960,
    height: 600,
};

#[test]
fn manifest_rejects_bad_atlas_or_scene_data() {
    for (field, invalid, diagnostic) in [
        (
            "/canvas_size",
            json!([32, 0]),
            "canvas size must be positive",
        ),
        (
            "/atlas/grid",
            json!([8, 0]),
            "atlas dimensions must be positive",
        ),
        (
            "/atlas/cell_size",
            json!([4294967295_u32, 16]),
            "atlas dimensions must be positive",
        ),
        (
            "/sprites/0/size",
            json!([-2, 1]),
            "sprite size must be positive",
        ),
        (
            "/sprites/0/tile",
            json!(64),
            "tile index 64 outside atlas range",
        ),
        (
            "/tile_layers/0/tiles/0",
            json!(64),
            "tile index 64 outside atlas range",
        ),
        (
            "/tile_layers/0/grid",
            json!([13, 7]),
            "cells must match a positive grid size",
        ),
        (
            "/sprites",
            json!(vec![
                json!({"position":[0,0], "size":[1,1], "tile":0});
                MAX_QUADS + 1
            ]),
            "exceeds the",
        ),
    ] {
        let mut manifest: Value = serde_json::from_str(SHOWCASE).unwrap();
        let scene = manifest["scenes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|scene| scene["id"] == "sprite-tiles")
            .unwrap();
        *scene["geometry"].pointer_mut(field).unwrap() = invalid;
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let error = Project::read_manifest(bytes.as_slice()).unwrap_err();
        let details = format!("{error:#}");
        assert!(
            details.contains("sprite-tiles") && details.contains(diagnostic),
            "{field}: {details}"
        );
    }
}

#[test]
fn manifest_atlas_size_must_match_cooked_texture() -> Result<()> {
    let project = Project::read_manifest(SHOWCASE.as_bytes())?;
    let index = project.scene_index(Some("sprite-tiles"))?;
    let Geometry::SpriteTiles(definition) = &project.scenes[index].geometry else {
        unreachable!()
    };
    let error = definition.validate_texture([128, 64]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expects 128x128, but texture is 128x64")
    );
    Ok(())
}

#[test]
fn tile_and_sprite_geometry_shares_atlas_and_obeys_painter_order() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&root)?;
    let index = project.scene_index(Some("sprite-tiles"))?;
    let atlas = project.scenes[index].texture_id().unwrap();
    let checker = project.scene_index(Some("checker"))?;
    assert_eq!(project.scenes[checker].texture_id(), Some(atlas));
    assert_eq!(
        project
            .texture_assets()
            .filter(|(id, _)| *id == atlas)
            .count(),
        1
    );
    assert!(project.asset_ids().any(|id| id == atlas));

    let mut scene = SceneRenderer::new(&project, index)?;
    let frame = scene.frame(&project, SHOWCASE_EXTENT, Duration::ZERO)?;
    let (quads, remainder) = frame.vertices.as_chunks::<QUAD_VERTICES>();
    assert!(remainder.is_empty());
    assert_eq!(quads.len(), 65);
    assert_eq!(quads[0][0].clip_position[..2], [-0.5625, 0.5]);
    assert_eq!(quads[0][0].uv, [16.5 / 128.0, 0.5 / 128.0]);
    let corners = [[0, 0], [7, 0], [0, 7], [7, 7]];
    for (quad, [column, row]) in quads[61..].iter().zip(corners) {
        let [x, y] = [column as f32 * 16.0, row as f32 * 16.0];
        assert_eq!(quad[0].uv, [(x + 0.5) / 128.0, (y + 0.5) / 128.0]);
        assert_eq!(quad[2].uv, [(x + 15.5) / 128.0, (y + 15.5) / 128.0]);
    }

    // The red sprite overlaps the first tile with a greater depth, which passes reverse-Z.
    let first_tile = quads[0];
    let red = quads[61];
    assert!(red[0].clip_position[0] < first_tile[2].clip_position[0]);
    assert!(red[2].clip_position[0] > first_tile[0].clip_position[0]);
    assert!(red[0].clip_position[1] > first_tile[2].clip_position[1]);
    assert!(red[2].clip_position[1] < first_tile[0].clip_position[1]);
    assert!(red[0].clip_position[2] > first_tile[0].clip_position[2]);
    assert!(
        quads
            .windows(2)
            .all(|pair| pair[0][0].clip_position[2] < pair[1][0].clip_position[2])
    );

    let before: Vec<_> = frame
        .vertices
        .iter()
        .map(|vertex| (vertex.clip_position, vertex.uv))
        .collect();
    scene.orbit(0.6, -0.5);
    scene.zoom(2.0);
    let after = scene.frame(&project, SHOWCASE_EXTENT, Duration::from_secs(1))?;
    assert!(
        after
            .vertices
            .iter()
            .map(|vertex| (vertex.clip_position, vertex.uv))
            .eq(before)
    );
    Ok(())
}

#[test]
fn canvas_fit_clips_offscreen_sprites_and_adjusts_uv() -> Result<()> {
    let mut definition: Scene2d = serde_json::from_value(json!({
        "canvas_size": [4, 2],
        "atlas": {"asset":"texture/test", "grid":[1, 1], "cell_size":[4, 4]},
        "sprites": [
            {"position": [-1, 0], "size": [2, 1], "tile": 0},
            {"position": [5, 0], "size": [1, 1], "tile": 0}
        ]
    }))?;
    definition.validate()?;
    let mut vertices = Vec::new();
    definition.append_vertices(Extent::default(), &mut vertices);
    assert!(vertices.is_empty());
    definition.append_vertices(
        Extent {
            width: 400,
            height: 400,
        },
        &mut vertices,
    );
    assert_eq!(vertices.len(), 6);
    assert_eq!(vertices[0].clip_position[..2], [-1.0, 0.5]);
    assert_eq!(vertices[2].clip_position[..2], [-0.5, 0.0]);
    assert_eq!(vertices[0].uv, [0.5, 0.125]);
    assert_eq!(vertices[2].uv, [0.875, 0.875]);

    definition.sprites[0].position[0] = f32::INFINITY;
    assert!(
        definition
            .validate()
            .unwrap_err()
            .to_string()
            .contains("sprite position must be finite")
    );
    Ok(())
}

fn text_scene() -> Result<Scene2d> {
    Ok(serde_json::from_value(json!({
        "canvas_size": [8, 4],
        "atlas": {"asset":"texture/test", "grid":[2, 2], "cell_size":[4, 4]},
        "sprites": [{"position":[0,0], "size":[8,4], "tile":0}],
        "font": {"first_tile":0, "first_ascii":65, "glyph_count":4},
        "text_runs": [
            {"position":[-1,0], "glyph_size":[2,2], "text":"A B\r\n C\n\nD"},
            {"position":[3,0], "glyph_size":[2,2], "text":"D"}
        ]
    }))?)
}

#[test]
fn bitmap_text_uses_canvas_clipping_space_advance_and_painter_order() -> Result<()> {
    let definition = text_scene()?;
    definition.validate()?;
    let mut vertices = Vec::new();
    definition.append_vertices(
        Extent {
            width: 800,
            height: 800,
        },
        &mut vertices,
    );
    let (quads, remainder) = vertices.as_chunks::<QUAD_VERTICES>();
    assert!(remainder.is_empty());
    let [sprite, a, b, c, d] = quads else {
        panic!("expected an opaque sprite and four visible glyphs");
    };
    assert_eq!(a[0].clip_position[..2], [-1.0, 0.5]);
    assert_eq!(a[2].clip_position[..2], [-0.75, 0.0]);
    assert_eq!(a[0].uv, [0.25, 0.0625]);
    assert_eq!(b[0].clip_position[..2], [-0.25, 0.5]);
    assert_eq!(b[0].uv, [0.5625, 0.0625]);
    assert_eq!(c[0].clip_position[..2], [-0.75, 0.0]);
    assert_eq!(c[0].uv, [0.0625, 0.5625]);
    assert_eq!(d[0].clip_position[..2], b[0].clip_position[..2]);
    assert_eq!(d[0].uv, [0.5625, 0.5625]);
    assert!(sprite[0].clip_position[2] < a[0].clip_position[2]);
    assert!(d[0].clip_position[2] > b[0].clip_position[2]);
    Ok(())
}

#[test]
fn invalid_bitmap_font_or_text_is_rejected() -> Result<()> {
    let mut scene = text_scene()?;
    let font = scene.font.take().unwrap();
    assert!(
        scene
            .validate()
            .unwrap_err()
            .to_string()
            .contains("text runs require a bitmap font")
    );
    scene.font = Some(font);
    for (first_tile, first_ascii, glyph_count, diagnostic) in [
        (0, 32, 4, "must cover a non-empty range"),
        (0, 65, 0, "must cover a non-empty range"),
        (0, 126, 2, "must cover a non-empty range"),
        (1, 65, 4, "glyph range must fit the atlas"),
        (u32::MAX, 65, 4, "glyph range overflows"),
    ] {
        scene.font = Some(BitmapFont {
            first_tile,
            first_ascii,
            glyph_count,
        });
        assert!(
            scene
                .validate()
                .unwrap_err()
                .to_string()
                .contains(diagnostic)
        );
    }

    let mut scene = text_scene()?;
    scene.text_runs[0].glyph_size = [0.0, 1.0];
    let error = scene.validate().unwrap_err();
    assert!(format!("{error:#}").contains("glyph size must be positive"));
    scene.text_runs[0].glyph_size = [1.0, 1.0];
    scene.text_runs[0].position = [1.0, f32::NAN];
    let error = scene.validate().unwrap_err();
    assert!(format!("{error:#}").contains("text position must be finite"));
    scene.text_runs[0].position = [1.0, 1.0];
    for text in ["E", "é", "A\tB", "A\rB"] {
        text.clone_into(&mut scene.text_runs[0].text);
        let error = scene.validate().unwrap_err();
        assert!(
            format!("{error:#}").contains("has no bitmap glyph"),
            "{text:?}"
        );
    }
    scene.text_runs[0].text = "A".repeat(MAX_QUADS - 2);
    scene.validate()?;
    scene.text_runs[0].text.push('A');
    let error = scene.validate().unwrap_err();
    assert!(format!("{error:#}").contains("batch exceeds the"));
    Ok(())
}

#[test]
fn cooked_font_cells_have_binary_alpha_and_opaque_tiles() -> Result<()> {
    let asset_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
    let id = AssetId::parse("texture/canvas-font")?;
    let texture = zeph_asset::load_texture(&asset_dir, &id)?;
    let pixels = texture.transcode(true)?;
    assert_eq!(texture.dimensions(), [128, 64]);
    assert!(pixels.srgb);
    assert!(!pixels.bc7);
    assert_eq!(pixels.mips.len(), 1);
    for tile in (0..94).chain(96..=102) {
        let mut transparent = 0;
        let mut opaque = 0;
        for y in 0..8 {
            for x in 0..8 {
                let pixel = (tile / 16 * 8 + y) * 128 + tile % 16 * 8 + x;
                match pixels.mips[0][pixel * 4 + 3] {
                    0 => transparent += 1,
                    255 => opaque += 1,
                    alpha => panic!("tile {tile} had alpha {alpha}"),
                }
            }
        }
        assert!(opaque > 0, "tile {tile} must contain visible pixels");
        assert_eq!(transparent > 0, tile < 94);
    }
    Ok(())
}
