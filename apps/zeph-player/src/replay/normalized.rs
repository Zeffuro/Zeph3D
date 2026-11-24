use zeph_render::action_replay::{Recorder, Recording};

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    use zeph_input::InputFrame;
    use zeph_render::{Project, SceneRenderer};

    const DIMENSIONS: [f32; 2] = [960.0, 600.0];
    use crate::replay::Replay;
    use serde_json::json;

    fn project(bindings: Option<serde_json::Value>) -> Result<Project> {
        let mut document = json!({
            "version":1,"title":"Replay","default_scene":"input",
            "scenes":[{"id":"input","title":"Input","background":[0,0,0],
                "geometry":{"type":"input_workshop"}}]
        });
        if let Some(bindings) = bindings {
            document["input_bindings"] = bindings;
        }
        Project::read_manifest(serde_json::to_vec(&document)?.as_slice())
    }

    #[test]
    fn a_tap_and_held_input_survive_rebinding_and_sparse_ticks() -> Result<()> {
        let original = project(None)?;
        let rebound = project(Some(json!({"bindings":[]})))?;
        let mut source = SceneRenderer::new(&original, 0)?;
        let mut copy = SceneRenderer::new(&rebound, 0)?;
        let raw = serde_json::to_vec(&json!({
            "ticks":6,"events":[
                {"tick":0,"event":{"type":"button","device":{"kind":"keyboard","id":0},"control":{"keyboard":"d"},"pressed":true}},
                {"tick":0,"event":{"type":"button","device":{"kind":"keyboard","id":0},"control":{"keyboard":"d"},"pressed":false}},
                {"tick":2,"event":{"type":"button","device":{"kind":"keyboard","id":0},"control":{"keyboard":"d"},"pressed":true}},
                {"tick":4,"event":{"type":"button","device":{"kind":"keyboard","id":0},"control":{"keyboard":"d"},"pressed":false}}
            ]
        }))?;
        let mut recorder = Recorder::new(&original, &source, 0, 6, None)?;
        Replay::parse(&raw)?.run(&original, &mut source, Some(&mut recorder))?;
        let recording = recorder.finish();
        let wire = serde_json::to_value(&recording)?;
        let ticks: Vec<_> = wire["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| frame["tick"].as_u64().unwrap())
            .collect();
        assert_eq!(ticks, [0, 2, 4]);
        let mut neutral = SceneRenderer::new(&rebound, 0)?;
        Replay::parse(&raw)?.run(&rebound, &mut neutral, None)?;
        assert_eq!(neutral.input_position(), Some([0.0, 0.0]));
        let stored = recording.encode()?;
        Recording::parse(&stored)?.run(&rebound, 0, &mut copy, DIMENSIONS)?;
        let position = source.input_position().unwrap();
        assert!((position[0] - 0.135).abs() < 1e-6);
        assert_eq!(copy.input_position(), Some(position));
        Ok(())
    }

    #[test]
    fn action_recordings_reject_unknown_schemas_duplicate_actions_and_duplicate_ticks() -> Result<()>
    {
        let project = project(None)?;
        let scene = SceneRenderer::new(&project, 0)?;
        let recording = Recorder::new(&project, &scene, 0, 4, None)?;
        let mut doc = serde_json::to_value(recording.finish())?;
        let validate = |doc: &serde_json::Value, reason: &str| {
            let error = Recording::parse(&serde_json::to_vec(doc).unwrap())
                .err()
                .unwrap();
            assert!(error.to_string().contains(reason), "{error}");
        };
        doc["action_schema_version"] = json!(3);
        validate(&doc, "unsupported action schema");
        doc["action_schema_version"] = json!(1);
        let frame = json!({"tick":1,"input":InputFrame::default()});
        doc["frames"] = json!([frame.clone(), frame.clone()]);
        validate(&doc, "strictly ordered");
        doc["frames"] = json!([frame]);
        doc["frames"][0]["input"]["players"][0]["pressed"] = json!(["move_left", "move_left"]);
        validate(&doc, "duplicate action");
        doc["frames"][0]["input"]["players"][0]["pressed"] = json!(["unknown"]);
        validate(&doc, "unknown variant");
        Ok(())
    }

    #[test]
    fn recordings_match_exported_scenes_without_editor_visibility() -> Result<()> {
        let document = json!({
            "version":1,"title":"Replay","default_scene":"course",
            "scenes":[{"id":"course","title":"Course","background":[0,0,0],
                "geometry":{"type":"entities",
                    "entities":[{"id":"actor","name":"Character"}],
                    "editor_states":{"actor":{"hidden":true,"locked":true}},
                    "character":{"actor":"actor","colliders":[]}
                }}]
        });
        let mut original = Project::read_manifest(serde_json::to_vec(&document)?.as_slice())?;
        let scene = SceneRenderer::new(&original, 0)?;
        let recording = Recorder::new(&original, &scene, 0, 0, None)?;

        let bytes = original
            .export_manifest()?
            .context("expected packaged manifest")?;
        let packaged = Project::read_manifest(bytes.as_slice())?;
        let mut copy = SceneRenderer::new(&packaged, 0)?;
        recording.finish().run(&packaged, 0, &mut copy, DIMENSIONS)
    }
}
