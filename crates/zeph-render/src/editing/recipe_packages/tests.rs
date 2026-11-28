use serde_json::{Value, json};

use super::*;
use crate::editing::{EditCommand, RecipeRequest};

fn workshop() -> Result<EditSession> {
    EditSession::read_manifest(
        br#"{
        "version":1,"title":"Workshop","default_scene":"first",
        "scenes":[
            {"id":"first","title":"First","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}},
            {"id":"second","title":"Second","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}
        ]
    }"#
        .as_slice(),
    )
}

fn starter() -> Value {
    json!({
        "schema": 1, "api": 1, "id": "starter", "version": 1,
        "capabilities": ["prefabs", "recipes"],
        "prefabs": {"starter-marker": {"version": 1, "entities": [
            {"id": "cube", "name": "Cube", "visual": {"type": "cube"}}
        ]}},
        "recipes": {"starter-marker": {
            "version": 1, "revision": 1, "title": "Marker", "prefab": "starter-marker",
            "parameters": {"size": {"type": "number", "default": 1.0, "min": 0.1, "max": 4.0,
                "targets": [{"field": "uniform_scale", "member": "cube"}]}}
        }}
    })
}

fn install(session: &mut EditSession, value: &Value) -> Result<()> {
    session.execute(EditCommand::InstallRecipePackage {
        package: Box::new(serde_json::from_value(value.clone())?),
    })
}

#[test]
fn late_incompatible_placement_leaves_entire_package_and_all_scenes_untouched() -> Result<()> {
    let mut session = workshop()?;
    let mut package = starter();
    install(&mut session, &package)?;
    for (scene, size) in [("first", 1.0), ("second", 3.0)] {
        let request = serde_json::from_value::<RecipeRequest>(json!({
            "recipe": "starter-marker", "scene": scene, "instance": "marker",
            "parameters": {"size": size}
        }))?;
        session.execute(EditCommand::ApplyRecipe { request })?;
    }
    let before = session.manifest_json()?;
    let revision = session.revision();
    package["version"] = json!(2);
    package["recipes"]["starter-marker"]["revision"] = json!(2);
    package["recipes"]["starter-marker"]["parameters"]["size"]["max"] = json!(2.0);
    let error = install(&mut session, &package).expect_err("second placement exceeds new range");
    assert!(format!("{error:#}").contains("second"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Undo {})?;
    assert!(
        session
            .inspect_scene("second")?
            .scene
            .entities()
            .unwrap()
            .entities
            .is_empty()
    );
    Ok(())
}

#[test]
fn package_dependency_pins_and_local_definition_edits_block_an_upgrade() -> Result<()> {
    let mut session = workshop()?;
    let mut package = starter();
    install(&mut session, &package)?;
    let dependent = json!({
        "schema":1,"api":1,"id":"tools","version":1,"capabilities":["recipes"],
        "recipes":{"tools-marker":{
            "version":1,"revision":1,"title":"Tools Marker","prefab":"starter-marker"
        }}
    });
    let error =
        install(&mut session, &dependent).expect_err("cross-package reference requires a pin");
    assert!(error.to_string().contains("dependency pin"));
    let mut dependent = dependent;
    dependent["dependencies"] = json!({"starter":1});
    install(&mut session, &dependent)?;
    package["version"] = json!(2);
    let error = install(&mut session, &package).expect_err("dependent still pins version one");
    assert!(error.to_string().contains("requires \"starter\" version 1"));
    session.execute(EditCommand::Undo {})?;

    let mut definition = session.project().recipes()["starter-marker"].clone();
    definition.revision = 2;
    definition.title = "Local title".into();
    session.execute(EditCommand::DefineRecipe {
        recipe: "starter-marker".into(),
        definition,
    })?;
    let manifest = session.manifest_json()?;
    let mut reopened = EditSession::read_manifest(manifest.as_slice())?;
    let error = install(&mut reopened, &package).expect_err("package should preserve local edits");
    assert!(error.to_string().contains("local edits"));
    assert_eq!(reopened.manifest_json()?, manifest);
    Ok(())
}

#[test]
fn coordinated_upgrade_validates_final_pins_and_commits_all_scenes_once() -> Result<()> {
    let mut session = workshop()?;
    let mut provider = starter();
    let mut dependent = json!({
        "schema":1,"api":1,"id":"accent","version":1,"capabilities":["recipes"],
        "dependencies":{"starter":1},
        "recipes":{"accent-marker":{
            "version":1,"revision":1,"title":"Accent Marker","prefab":"starter-marker",
            "parameters":{"size":{"type":"number","default":1.0,"min":0.1,"max":4.0,
                "targets":[{"field":"uniform_scale","member":"cube"}]}}
        }}
    });
    let packages = |provider: &Value, dependent: &Value| -> Result<Vec<RecipePackage>> {
        Ok(serde_json::from_value(json!([dependent, provider]))?)
    };
    let both = packages(&provider, &dependent)?;
    let summary = session.preview_recipe_packages(&both)?;
    assert_eq!(
        summary
            .iter()
            .map(|plan| plan.id.as_str())
            .collect::<Vec<_>>(),
        ["accent", "starter"]
    );
    session.execute(EditCommand::InstallRecipePackages { packages: both })?;
    for (scene, recipe, size) in [
        ("first", "starter-marker", 1.0),
        ("second", "accent-marker", 3.0),
    ] {
        session.execute(EditCommand::ApplyRecipe {
            request: serde_json::from_value(json!({
                "recipe":recipe,"scene":scene,"instance":"marker","parameters":{"size":size}
            }))?,
        })?;
    }
    let before = session.manifest_json()?;
    let revision = session.revision();

    provider["version"] = json!(2);
    provider["recipes"]["starter-marker"]["revision"] = json!(2);
    provider["prefabs"]["starter-marker"]["entities"][0]["name"] = json!("Second cube");
    dependent["version"] = json!(2);
    dependent["dependencies"] = json!({"starter":2});
    dependent["recipes"]["accent-marker"]["revision"] = json!(2);
    dependent["recipes"]["accent-marker"]["parameters"]["size"]["max"] = json!(2.0);
    assert!(install(&mut session, &provider).is_err());
    assert!(install(&mut session, &dependent).is_err());
    let rejected = packages(&provider, &dependent)?;
    let error = session
        .execute(EditCommand::InstallRecipePackages { packages: rejected })
        .expect_err("the second scene still has size 3");
    assert!(format!("{error:#}").contains("second"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);

    dependent["recipes"]["accent-marker"]["parameters"]["size"]["max"] = json!(5.0);
    let accepted = packages(&provider, &dependent)?;
    let duplicate = vec![accepted[0].clone(), accepted[0].clone()];
    assert!(session.preview_recipe_packages(&duplicate).is_err());
    let summary = session.preview_recipe_packages(&accepted)?;
    assert!(
        summary
            .iter()
            .all(|plan| plan.changed && plan.refreshed == 1)
    );
    assert_eq!(session.manifest_json()?, before);
    let effects = session.execute_for_scene(
        EditCommand::InstallRecipePackages {
            packages: accepted.clone(),
        },
        "first",
    )?;
    assert!(effects.entities);
    let updated = session.manifest_json()?;
    assert_eq!(session.revision(), revision + 1);
    assert!(
        session
            .project()
            .recipe_packages()
            .values()
            .all(|pin| pin.version == 2)
    );
    for scene in ["first", "second"] {
        let scene = session.inspect_scene(scene)?.scene;
        let entities = scene.entities().unwrap();
        assert_eq!(
            entities.prefab_instances[0]
                .recipe
                .as_ref()
                .unwrap()
                .revision,
            2
        );
        assert!(
            entities
                .entities
                .iter()
                .any(|entity| entity.name == "Second cube")
        );
    }
    let effects = session.execute_for_scene(
        EditCommand::InstallRecipePackages { packages: accepted },
        "first",
    )?;
    assert!(!effects.entities);
    assert_eq!(session.revision(), revision + 1);
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "second")?
            .entities
    );
    assert_eq!(session.manifest_json()?, before);
    assert!(
        session
            .execute_for_scene(EditCommand::Redo {}, "first")?
            .entities
    );
    assert_eq!(session.manifest_json()?, updated);
    Ok(())
}
