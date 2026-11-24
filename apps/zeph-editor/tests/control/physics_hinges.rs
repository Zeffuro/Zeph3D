use super::*;

#[test]
fn hinge_edits_validate_undo_and_save_through_control() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, br#"{
        "version":1,"title":"Hinges","default_scene":"lab","scenes":[{
            "id":"lab","title":"Lab","background":[0,0,0],"geometry":{
                "type":"physics_2d","gravity":[0,-9.81],"bodies":[
                    {"kind":"static","position":[0,0],"color":[0.2,0.3,0.4],"collider":{"type":"box","half_extents":[0.2,0.2]}},
                    {"position":[0.5,0],"color":[0.9,0.4,0.1],"collider":{"type":"box","half_extents":[0.5,0.1]}}
                ]
            }
        }]
    }"#)?;
    let edit = |bodies| {
        json!({"kind":"invoke","action":"set_physics_hinges","edit":{
            "command":"set_physics_hinges","scene":"lab","joints":[{
                "bodies":bodies,"local_anchors":[[0,0,0],[-0.5,0,0]]
            }]
        }})
    };
    let inspect = || json!({"kind":"inspect"});
    let replies = request_all(
        &manifest,
        &[
            edit([0, 1]),
            edit([0, 0]),
            edit([0, 1]),
            inspect(),
            json!({"kind":"invoke","action":"undo"}),
            inspect(),
            json!({"kind":"invoke","action":"redo"}),
            json!({"kind":"invoke","action":"save"}),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply.get("error").is_some(), index == 1, "{reply}");
    }
    assert_eq!(replies[3]["result"]["revision"], 1);
    assert_eq!(
        replies[3]["result"]["scene"]["geometry"]["joints"][0]["bodies"],
        json!([0, 1])
    );
    assert_eq!(replies[5]["result"]["revision"], 0);
    assert!(replies[5]["result"]["scene"]["geometry"]["joints"].is_null());

    let reopened = request_all(&manifest, &[inspect()])?;
    assert_eq!(
        reopened[0]["result"]["scene"]["geometry"]["joints"],
        replies[3]["result"]["scene"]["geometry"]["joints"]
    );
    assert_eq!(reopened[0]["result"]["dirty"], false);
    Ok(())
}
