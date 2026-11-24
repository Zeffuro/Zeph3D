use crate::{EntityTransform, EntityVisual};

use super::*;

fn point(x: u16, z: u16) -> Cell {
    Cell { x, z }
}

fn cube(id: &str, position: [f32; 3], scale: [f32; 3]) -> Entity {
    Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        transform: EntityTransform {
            translation: position,
            scale,
            ..Default::default()
        },
        visual: Some(EntityVisual::Cube),
        components: Default::default(),
    }
}

fn fixture() -> (EntityScene, NavigationSettings) {
    let mut scene = EntityScene::new(vec![cube("unit", [4.5, 0.3, 4.5], [0.2; 3])]);
    scene.terrain = Some(TerrainSettings {
        origin: [0.0; 3],
        cell_size: 1.0,
        width: 7,
        depth: 7,
        heights: vec![0.0; 49],
        ..Default::default()
    });
    let settings = NavigationSettings {
        grid: NavigationGridSettings {
            width: 8,
            height: 8,
            cell_size: 2.0,
            origin: [-1.0; 2],
        },
        obstacles: Vec::new(),
        units: vec!["unit".into()],
        speed: 5.0,
        seed: 1,
        crowd_avoidance: false,
        lane: None,
        bake: Some(NavigationBakeSettings::default()),
    };
    (scene, settings)
}

#[test]
fn slope_uses_both_terrain_triangles_and_accepts_the_limit() {
    let (mut scene, mut settings) = fixture();
    let terrain = scene.terrain.as_mut().unwrap();
    terrain.heights[7] = 1.0;
    terrain.heights[8] = 1.0;
    assert!(!exceeds_slope(terrain, point(0, 0), 45.0));
    assert!(exceeds_slope(terrain, point(0, 0), 44.999));
    terrain.heights[7] = 0.0;
    // The alternate diagonal would give two 45-degree triangles in this cell.
    settings.bake.as_mut().unwrap().max_slope_degrees = 50.0;
    settings.bake_terrain(&scene).unwrap();
    let data = settings.bake.unwrap().data.unwrap();
    assert!(data.blocked.contains(&point(0, 0)));
    assert_eq!(data.grid.width, 6);
    assert_eq!(data.grid.height, 6);
    assert_eq!(data.grid.cell_size, 1.0);
    assert_eq!(data.grid.origin, [0.0; 2]);
}

#[test]
fn rotated_blocker_projection_and_radius_reserve_clearance() {
    let (mut scene, mut settings) = fixture();
    scene
        .entities
        .push(cube("barrier", [2.5, 0.5, 2.5], [0.2, 0.7, 0.1]));
    settings.obstacles.push("barrier".into());
    settings.bake.as_mut().unwrap().agent_radius = 0.0;
    settings.bake_terrain(&scene).unwrap();
    let (grid, _) = settings.resolve(&scene).unwrap();
    assert!(grid.is_open(point(2, 1)) && !grid.is_open(point(2, 2)));

    scene.entities[1].transform.rotation_degrees[0] = 90.0;
    assert_eq!(settings.bake_status(&scene), NavigationBakeStatus::Stale);
    settings.bake_terrain(&scene).unwrap();
    let (grid, _) = settings.resolve(&scene).unwrap();
    assert!(!grid.is_open(point(2, 1)) && !grid.is_open(point(2, 3)));
    assert!(grid.is_open(point(1, 2)));

    settings.bake.as_mut().unwrap().agent_radius = 0.5;
    settings.bake_terrain(&scene).unwrap();
    let (grid, _) = settings.resolve(&scene).unwrap();
    assert!(!grid.is_open(point(1, 2)));
    assert!(grid.is_open(point(0, 2)));

    settings.bake.as_mut().unwrap().agent_radius = 0.51;
    settings.bake_terrain(&scene).unwrap();
    let (grid, _) = settings.resolve(&scene).unwrap();
    assert!(!grid.is_open(point(0, 2)) && !grid.is_open(point(5, 5)));
    assert!(grid.is_open(point(4, 4)));
}

#[test]
fn bake_roundtrip_tracks_geometry_without_requiring_rebuild_for_other_edits() {
    let (mut scene, mut settings) = fixture();
    scene.entities.extend([
        cube("first", [2.5, 0.5, 2.5], [0.2; 3]),
        cube("second", [3.5, 0.5, 3.5], [0.2; 3]),
    ]);
    settings.obstacles = vec!["first".into(), "second".into()];
    assert_eq!(
        settings.bake_status(&scene),
        NavigationBakeStatus::NeedsBake
    );
    assert_eq!(settings.effective_grid(), settings.grid);
    assert!(settings.resolve(&scene).is_err());
    settings.bake_terrain(&scene).unwrap();
    let encoded = serde_json::to_string(&settings).unwrap();
    let mut restored: NavigationSettings = serde_json::from_str(&encoded).unwrap();
    assert_eq!(restored, settings);
    assert_eq!(restored.effective_grid().width, 6);
    restored.obstacles.reverse();
    restored.seed += 1;
    restored.speed += 1.0;
    scene.entities[0].transform.translation[0] += 0.25;
    scene.entities[1].transform.translation[1] += 1.0;
    scene.terrain.as_mut().unwrap().low_color = [0.15; 3];
    assert_eq!(restored.bake_status(&scene), NavigationBakeStatus::Ready);
    restored.resolve(&scene).unwrap();

    scene.terrain.as_mut().unwrap().heights[0] = 0.25;
    assert_eq!(restored.bake_status(&scene), NavigationBakeStatus::Stale);
    assert!(restored.validate(&scene).is_ok());
    assert!(restored.resolve(&scene).is_err());
    scene.terrain = None;
    assert_eq!(
        restored.bake_status(&scene),
        NavigationBakeStatus::MissingTerrain
    );
    assert!(restored.validate(&scene).is_ok());
    assert!(restored.resolve(&scene).is_err());
}

#[test]
fn rejects_mask_corruption_even_with_a_recomputed_checksum_for_duplicates() {
    let (mut scene, mut settings) = fixture();
    scene
        .entities
        .push(cube("barrier", [2.5, 0.5, 2.5], [0.2; 3]));
    settings.obstacles.push("barrier".into());
    settings.bake_terrain(&scene).unwrap();
    let mut data = settings.bake.as_ref().unwrap().data.clone().unwrap();
    data.blocked.clear();
    settings.bake.as_mut().unwrap().data = Some(data);
    assert_eq!(settings.bake_status(&scene), NavigationBakeStatus::Stale);
    assert!(
        settings
            .validate(&scene)
            .unwrap_err()
            .to_string()
            .contains("checksum")
    );
    assert!(settings.resolve(&scene).is_err());

    settings.bake_terrain(&scene).unwrap();
    let data = settings.bake.as_mut().unwrap().data.as_mut().unwrap();
    assert_eq!(data.blocked, vec![point(2, 2)]);
    data.blocked.push(point(2, 2));
    data.checksum = data.checksum();
    assert!(
        settings
            .validate(&scene)
            .unwrap_err()
            .to_string()
            .contains("unique")
    );
}

#[test]
fn failed_bake_preserves_the_previous_artifact() {
    let (mut scene, mut settings) = fixture();
    scene
        .entities
        .push(cube("barrier", [2.5, 0.5, 2.5], [0.2; 3]));
    settings.obstacles.push("barrier".into());
    settings.bake_terrain(&scene).unwrap();
    let before = settings.clone();
    scene.entities[1].transform.translation = [4.5, 0.5, 4.5];
    assert_eq!(settings.bake_status(&scene), NavigationBakeStatus::Stale);
    assert!(settings.validate(&scene).is_ok());
    assert!(
        settings
            .bake_terrain(&scene)
            .unwrap_err()
            .to_string()
            .contains("blocked cell")
    );
    assert_eq!(settings, before);
}
