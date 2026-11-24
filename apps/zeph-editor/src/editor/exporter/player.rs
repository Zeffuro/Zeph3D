use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_pack::Receipt;

use super::LaunchRequest;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    Running,
    Stopping,
    Exited,
    Stopped,
    Failed,
}

#[derive(Clone, Serialize)]
pub(super) struct PlayerInspection {
    pub path: PathBuf,
    pub pid: u32,
    pub state: State,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct Player {
    child: Option<Child>,
    last: Option<PlayerInspection>,
}

impl Player {
    pub fn inspect(&self) -> Option<&PlayerInspection> {
        self.last.as_ref()
    }

    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    pub fn launch(&mut self, receipt: Option<&Receipt>, request: LaunchRequest) -> Result<()> {
        self.poll();
        ensure!(
            self.child.is_none(),
            "A standalone player is already running"
        );
        ensure!(
            request
                .scene
                .as_ref()
                .is_none_or(|scene| !scene.trim().is_empty()),
            "Scene ID must not be blank"
        );
        ensure!(request.frames != Some(0), "Frame count must be positive");
        let receipt = receipt.context("Export a standalone package first")?;
        let path = receipt
            .player
            .as_ref()
            .context("Package has no standalone player")?;
        let output = receipt
            .output
            .as_ref()
            .context("Package has no output directory")?;
        ensure!(
            path.is_file() && output.join("project.json").is_file(),
            "Standalone package is missing its player or project at {}",
            output.display()
        );

        let editor = std::env::current_exe().context("Locate editor executable")?;
        let working_dir = editor.parent().context("Editor has no working directory")?;
        let mut command = Command::new(path);
        command
            .current_dir(working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(scene) = request.scene {
            command.args(["--scene", &scene]);
        }
        if let Some(frames) = request.frames {
            command.args(["--frames", &frames.to_string()]);
        }
        if request.mute {
            command.arg("--mute");
        }
        let child = command
            .spawn()
            .with_context(|| format!("Launch standalone player {}", path.display()))?;
        self.last = Some(PlayerInspection {
            path: path.clone(),
            pid: child.id(),
            state: State::Running,
            exit_code: None,
            error: None,
        });
        self.child = Some(child);
        Ok(())
    }

    pub fn poll(&mut self) {
        let Some(child) = &mut self.child else {
            return;
        };
        let last = self.last.as_mut().expect("owned player status");
        match child.try_wait() {
            Ok(Some(status)) => {
                self.child = None;
                last.exit_code = status.code();
                last.error = None;
                last.state = if last.state == State::Stopping {
                    State::Stopped
                } else if status.success() {
                    State::Exited
                } else {
                    last.error = Some(format!("Standalone player exited with {status}"));
                    State::Failed
                };
            }
            Ok(None) => {}
            Err(error) => {
                last.error = Some(format!("Check standalone player status: {error}"));
            }
        }
    }

    pub fn stop(&mut self) -> bool {
        self.poll();
        let Some(child) = &mut self.child else {
            return false;
        };
        let last = self.last.as_mut().expect("owned player status");
        if last.state == State::Stopping {
            return false;
        }
        match child.kill() {
            Ok(()) => {
                last.state = State::Stopping;
                last.error = None;
                true
            }
            Err(error) => {
                last.error = Some(format!("Stop standalone player: {error}"));
                false
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child
            && (matches!(child.try_wait(), Ok(Some(_))) || child.kill().is_ok())
        {
            let _ = child.wait();
        }
    }
}
