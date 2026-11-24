use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::{Entity, EntityTransform, EntityVisual};

fn manifest() -> Value {
    json!({
        "version": 1,
        "title": "Signal fixtures",
        "default_scene": "workshop",
        "scenes": [{
            "id": "workshop",
            "title": "Workshop",
            "background": [0.0, 0.0, 0.0],
            "geometry": {"type": "entities", "entities": []}
        }],
        "prefabs": {
            "display": {
                "version": 1,
                "entities": [{"id": "stand", "name": "Stand"}],
                "instances": [{"anchor": "stand", "prefab": "beacon-fixture"}]
            },
            "beacon-fixture": {
                "version": 1,
                "entities": [{
                    "id": "beacon",
                    "name": "Beacon",
                    "visual": {"type": "mesh", "asset": "mesh/beacon"}
                }]
            }
        },
        "recipes": {
            "signal": {
                "version": 1,
                "revision": 3,
                "title": "Signal display",
                "prefab": "display",
                "requires": ["engine.entities", "engine.prefabs"],
                "parameters": {
                    "height": {
                        "type": "number", "default": 1.0, "min": -1.0, "max": 2.0,
                        "targets": [
                            {"field": "translation", "member": "stand/beacon", "axis": "y"},
                            {"field": "translation", "member": "stand", "axis": "x"}
                        ]
                    },
                    "tilt": {
                        "type": "number", "default": -15.0, "min": -90.0, "max": 90.0,
                        "targets": [
                            {"field": "rotation_degrees", "member": "stand/beacon", "axis": "z"}
                        ]
                    },
                    "magnification": {
                        "type": "number", "default": 1.0, "min": 0.25, "max": 4.0,
                        "targets": [
                            {"field": "uniform_scale", "member": "stand/beacon"},
                            {"field": "scale", "member": "stand", "axis": "y"}
                        ]
                    },
                    "label": {
                        "type": "text", "default": "Signal",
                        "targets": [{"field": "name", "member": "stand/beacon"}]
                    }
                }
            }
        }
    })
}

fn read(manifest: &Value) -> Result<Project> {
    Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
}

#[test]
fn expands_defaults_and_values_into_sparse_nested_prefab_overrides() -> Result<()> {
    let project = read(&manifest())?;
    let inspection = project.inspect_recipe("signal")?;
    assert!(inspection.usable);
    assert_eq!(inspection.assets, [AssetId::parse("mesh/beacon")?]);

    let values = RecipeValues::from([
        ("label".into(), RecipeValue::Text("South".into())),
        ("height".into(), RecipeValue::Number(1.75)),
    ]);
    let expansion = project.expand_recipe("signal", &values)?;
    assert_eq!(expansion.prefab, "display");
    assert_eq!(expansion.revision, 3);
    assert_eq!(
        expansion.parameters["magnification"],
        RecipeValue::Number(1.0)
    );
    assert_eq!(expansion.assets, inspection.assets);
    assert_eq!(expansion.overrides.len(), 2);

    let patch = &expansion.overrides["stand/beacon"];
    assert_eq!(patch.transform.translation, [None, Some(1.75), None]);
    assert_eq!(patch.transform.scale, [Some(1.0); 3]);
    let mut entity = Entity {
        id: "beacon".into(),
        name: "Beacon".into(),
        parent: Some("ancestor".into()),
        transform: EntityTransform {
            translation: [3.0, 0.0, 5.0],
            ..Default::default()
        },
        visual: Some(EntityVisual::Cube),
        components: Default::default(),
    };
    patch.apply_to(&mut entity)?;
    assert_eq!(entity.name, "South");
    assert_eq!(entity.transform.translation, [3.0, 1.75, 5.0]);
    assert_eq!(entity.transform.rotation_degrees, [0.0, 0.0, -15.0]);
    assert_eq!(entity.parent.as_deref(), Some("ancestor"));
    assert_eq!(entity.visual, Some(EntityVisual::Cube));
    assert_eq!(
        expansion.overrides["stand"].transform.scale,
        [None, Some(1.0), None]
    );
    assert_eq!(
        serde_json::to_value(&project)?["recipes"],
        manifest()["recipes"]
    );
    Ok(())
}

#[test]
fn reports_unavailable_dependencies_without_blocking_project_load() -> Result<()> {
    let mut fixture = manifest();
    fixture["recipes"]["signal"]["requires"] = json!(["engine.prefabs", "plugin.lighting"]);
    fixture["recipes"]["signal"]["assets"] = json!(["mesh/missing"]);
    fixture["recipes"]["signal"]["parameters"]["height"]["targets"][0]["member"] =
        json!("stand/missing");
    let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::read_with_assets(&showcase, serde_json::to_vec(&fixture)?.as_slice())?;
    let inspection = project.inspect_recipe("signal")?;
    assert!(!inspection.usable);
    assert_eq!(inspection.missing_modules, ["plugin.lighting"]);
    assert_eq!(inspection.missing_assets, [AssetId::parse("mesh/missing")?]);
    assert_eq!(inspection.missing_members, ["stand/missing"]);
    assert_eq!(inspection.assets.len(), 2);
    let error = project
        .expand_recipe("signal", &Default::default())
        .unwrap_err()
        .to_string();
    for dependency in ["plugin.lighting", "stand/missing", "mesh/missing"] {
        assert!(error.contains(dependency), "{error}");
    }

    fixture["recipes"]["signal"]["prefab"] = json!("missing-display");
    let project = read(&fixture)?;
    let inspection = project.inspect_recipe("signal")?;
    assert_eq!(inspection.missing_prefabs, ["missing-display"]);
    assert!(!inspection.usable);
    assert!(project.inspect_recipe("unknown-recipe").is_err());
    Ok(())
}

#[test]
fn rejects_unknown_invalid_or_out_of_range_parameter_values() -> Result<()> {
    let project = read(&manifest())?;
    for (name, value, expected_error) in [
        (
            "unknown",
            RecipeValue::Text("value".into()),
            "unknown parameter",
        ),
        (
            "height",
            RecipeValue::Text("value".into()),
            "expected a number",
        ),
        ("height", RecipeValue::Number(3.0), "finite number"),
        ("height", RecipeValue::Number(f32::NAN), "finite number"),
        ("label", RecipeValue::Number(1.0), "expected text"),
        (
            "label",
            RecipeValue::Text("signal\nbeacon".into()),
            "entity name",
        ),
    ] {
        let error = project
            .expand_recipe("signal", &RecipeValues::from([(name.into(), value)]))
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected_error), "{error:#}");
    }
    Ok(())
}

#[test]
fn rejects_malformed_declaration_and_overlapping_targets() {
    for (field, value, expected) in [
        ("version", json!(2), "unsupported recipe version"),
        ("revision", json!(0), "revision must be positive"),
        (
            "requires",
            json!(["engine.prefabs", "engine.prefabs"]),
            "duplicate required module",
        ),
        (
            "assets",
            json!(["mesh/beacon", "mesh/beacon"]),
            "duplicate required mesh asset",
        ),
    ] {
        let mut fixture = manifest();
        fixture["recipes"]["signal"][field] = value;
        let error = read(&fixture).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
    for (parameter, field, value, expected) in [
        ("height", "default", json!(3.0), "invalid numeric bounds"),
        ("height", "targets", json!([]), "has no targets"),
        (
            "height",
            "targets",
            json!([{"field": "name", "member": "stand"}]),
            "unknown variant",
        ),
        ("label", "default", json!("  "), "invalid name default"),
        ("magnification", "min", json!(0.0), "positive minimum"),
        (
            "magnification",
            "targets",
            json!([
                {"field": "uniform_scale", "member": "stand/beacon"},
                {"field": "scale", "member": "stand/beacon", "axis": "z"}
            ]),
            "duplicate recipe target",
        ),
    ] {
        let mut fixture = manifest();
        fixture["recipes"]["signal"]["parameters"][parameter][field] = value;
        let error = read(&fixture).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }

    let mut fixture = manifest();
    fixture["recipes"]["signal"]["parameters"]["same-height"] =
        fixture["recipes"]["signal"]["parameters"]["height"].clone();
    let error = read(&fixture).unwrap_err();
    assert!(
        format!("{error:#}").contains("duplicate recipe target"),
        "{error:#}"
    );
}

#[test]
fn rejects_duplicate_recipe_and_parameter_ids() -> Result<()> {
    let fixture = manifest();
    let json = fixture.to_string();
    for (key, value) in [
        ("signal", &fixture["recipes"]["signal"]),
        (
            "height",
            &fixture["recipes"]["signal"]["parameters"]["height"],
        ),
    ] {
        let marker = format!("{key:?}:");
        let invalid = json.replacen(&marker, &format!("{marker}{value},{marker}"), 1);
        let error = Project::read_manifest(invalid.as_bytes()).unwrap_err();
        assert!(format!("{error:#}").contains("duplicate key"), "{error:#}");
    }
    Ok(())
}

#[test]
fn version_one_project_without_library_keeps_its_shape() -> Result<()> {
    let mut fixture = manifest();
    fixture.as_object_mut().unwrap().remove("recipes");
    let project = read(&fixture)?;
    assert!(project.recipes().is_empty());
    let value = serde_json::to_value(project)?;
    assert!(value.get("recipes").is_none());
    assert_eq!(value["version"], 1);
    Ok(())
}
