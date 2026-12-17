use super::super::*;
use crate::editor::{
    Document, Editor,
    play::Command as Play,
    project_rust::{Build, BuildAction},
};
use eframe::egui;
use serde_json::json;

const FAULT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/zeph-render/src/entity_runtime/wasm_tests/ray_guest.wasm"
));
const FIX: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/assets/plugin/shuttle.wasm"
));

struct Trial {
    _root: tempfile::TempDir,
    editor: Editor,
    asset: AssetId,
    source: PathBuf,
    output: PathBuf,
}

impl Trial {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let source = scaffold(root.path(), &ModuleName::parse("lift")?)?;
        let output = root.path().join("assets/plugin/lift.wasm");
        fs::create_dir_all(output.parent().unwrap())?;
        fs::write(&output, FAULT)?;
        fs::write(output.with_file_name("peer.wasm"), FIX)?;
        let asset = AssetId::parse("plugin/lift")?;
        let manifest = json!({
            "version":1,"title":"Recovery","default_scene":"lab",
            "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{
                "id":"lift","name":"Lift","visual":{"type":"cube"},
                "components":[{"type":"zeph/wasm-script","version":1,"fields":{"source":asset}}]
            },{
                "id":"peer","name":"Peer","visual":{"type":"cube"},
                "components":[{"type":"zeph/wasm-script","version":1,"fields":{"source":"plugin/peer"}}]
            }]}}]
        });
        fs::write(
            root.path().join("project.json"),
            serde_json::to_vec(&manifest)?,
        )?;
        let (document, session) = Document::load(root.path())?;
        let mut editor = Editor::from_session(session, root.path(), None);
        editor.document = Some(document);
        let mut trial = Self {
            _root: root,
            editor,
            source,
            output,
            asset,
        };
        trial.fail()?;
        Ok(trial)
    }

    fn fail(&mut self) -> Result<()> {
        self.editor.change_play(Play::Start)?;
        self.editor.change_play(Play::Pause)?;
        self.editor.change_play(Play::Advance { ticks: 3 })?;
        let state = self.editor.play.state();
        assert_eq!(state["script_fault_count"], 1);
        assert_eq!(state["script_faults"][0]["source"], "plugin/lift");
        Ok(())
    }

    fn queue(&mut self, wasm: &[u8]) -> Result<()> {
        let editor = &mut self.editor;
        let point = editor.rust_restart_point(&self.asset)?;
        let (send, reports) = mpsc::sync_channel(1);
        let candidate = Candidate {
            source: SourceSnapshot::read(self._root.path(), &self.asset)?,
            wasm: wasm.to_vec(),
        };
        send.send(BuildReport {
            result: Ok(candidate),
            log: String::new(),
            diagnostics: Vec::new(),
        })
        .unwrap();
        editor.project_rust.running = Some(Build {
            job: BuildJob {
                cancelled: Arc::new(AtomicBool::new(false)),
                reports,
            },
            asset: self.asset.clone(),
            destination: editor.assets.rust_plugin_destination(&self.asset)?,
            action: BuildAction::Restart(point),
        });
        assert_eq!(editor.project_rust.inspect()["status"], "building");
        Ok(())
    }

    fn reject(&mut self, expected: &[u8]) -> Result<()> {
        let before = self.editor.play.state();
        assert!(!self.editor.poll_rust_build(&egui::Context::default()));
        assert_eq!(self.editor.project_rust.inspect()["status"], "failed");
        assert_eq!(self.editor.play.state(), before);
        assert_eq!(fs::read(&self.output)?, expected);
        Ok(())
    }
}

#[test]
fn rust_rebuild_publishes_only_after_a_paused_scene_can_be_created() -> Result<()> {
    let mut t = Trial::new()?;
    assert!(
        t.editor
            .rust_restart_point(&AssetId::parse("plugin/other")?)
            .is_err()
    );
    t.editor.change_play(Play::Resume)?;
    assert!(t.editor.rust_restart_point(&t.asset).is_err());
    t.editor.change_play(Play::Pause)?;
    t.queue(b"invalid module")?;
    t.reject(FAULT)?;
    t.queue(FIX)?;
    assert!(t.editor.poll_rust_build(&egui::Context::default()));
    let status = t.editor.project_rust.inspect();
    assert_eq!(status["status"], "succeeded", "{status}");
    assert_eq!(fs::read(&t.output)?, FIX);
    let state = t.editor.play.state();
    assert_eq!(state["tick"], 0);
    assert_eq!(state["mode"], "paused");
    assert_eq!(state["script_fault_count"], 0);
    t.editor.change_play(Play::Advance { ticks: 4 })?;
    assert_eq!(t.editor.play.state()["script_fault_count"], 0);
    Ok(())
}

#[test]
fn rust_rebuild_rejects_late_reports_after_step_stop_or_same_tick_reopen() -> Result<()> {
    let mut t = Trial::new()?;
    t.queue(FIX)?;
    assert!(t.editor.change_play(Play::RestartScripts).is_err());
    t.editor.change_play(Play::Step)?;
    t.reject(FAULT)?;
    t.queue(FIX)?;
    t.editor.change_play(Play::Stop)?;
    t.reject(FAULT)?;
    t.fail()?;
    t.queue(FIX)?;
    t.editor.change_play(Play::Stop)?;
    t.fail()?;
    t.reject(FAULT)
}

#[test]
fn rust_rebuild_preserves_external_changes_and_cancelled_output() -> Result<()> {
    let mut t = Trial::new()?;
    t.queue(FIX)?;
    t.editor.project_rust.running.as_ref().unwrap().job.cancel();
    t.reject(FAULT)?;
    t.queue(FIX)?;
    fs::write(&t.source, "compile_error!(\"newer source\");")?;
    t.reject(FAULT)?;
    t.queue(FIX)?;
    let external = [FAULT, &[0, 2, 1, b'x']].concat();
    fs::write(&t.output, &external)?;
    t.reject(&external)
}

#[test]
fn rust_rebuild_keeps_both_the_session_and_plugin_when_a_peer_cannot_load() -> Result<()> {
    let mut t = Trial::new()?;
    t.queue(FIX)?;
    fs::write(t.output.with_file_name("peer.wasm"), b"broken peer")?;
    t.reject(FAULT)?;
    let status = t.editor.project_rust.inspect();
    assert!(
        status["message"]
            .as_str()
            .unwrap()
            .contains("replacement scene"),
        "{status}"
    );
    t.editor.change_play(Play::Step)?;
    assert_eq!(t.editor.play.state()["tick"], 4);
    Ok(())
}
