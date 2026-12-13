use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_pack::Receipt;

use super::{LaunchRequest, PlayBackend, adjacent_player};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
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

    pub fn package_path(receipt: &Receipt) -> Result<PathBuf> {
        if receipt.checked_player {
            return receipt.verify_launch().context(
                "Cannot run the Checked package. Restore its exported files or export it again",
            );
        }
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
        Ok(path.clone())
    }

    pub fn launch(&mut self, path: &Path, request: LaunchRequest) -> Result<()> {
        let editor = std::env::current_exe().context("Locate editor executable")?;
        let working_dir = editor.parent().context("Editor has no working directory")?;
        self.spawn(path, working_dir, None, request, None, None)
    }

    pub fn source_executable() -> Result<PathBuf> {
        let editor = std::env::current_exe().context("Locate editor executable")?;
        let path = adjacent_player(&editor);
        ensure!(
            path.is_file(),
            "Standalone player is missing at {}",
            path.display()
        );
        Ok(path)
    }

    pub fn launch_source(
        &mut self,
        project: &Path,
        scene: String,
        backend: PlayBackend,
        graphics_preset: zeph_render::settings::GraphicsPreset,
        config: Option<zeph_streamline::Configuration>,
    ) -> Result<Option<String>> {
        let path = Self::source_executable()?;
        let working_dir = project
            .parent()
            .context("Project has no working directory")?;
        let (runtime, notice) = if let Some(mut config) = config {
            let vulkan = backend == PlayBackend::NativeVulkan;
            if vulkan {
                config.frame_generation = false;
            }
            match zeph_streamline::cache_root().and_then(|cache| {
                let install = zeph_streamline::verify_cache(&cache, config)?;
                ensure!(
                    !vulkan
                        || zeph_streamline::bridge_supports_vulkan(
                            &install.directory.join(zeph_streamline::BRIDGE_NAME)
                        ),
                    "Repeat setup with a Vulkan-capable Zeph3D tool build"
                );
                Ok(install)
            }) {
                Ok(install) => (Some(install.directory), None),
                Err(error) => (
                    None,
                    Some(format!(
                        "NVIDIA runtime unavailable. Open Project Settings → NVIDIA DLSS. {error:#}"
                    )),
                ),
            }
        } else {
            (None, None)
        };
        self.spawn(
            &path,
            working_dir,
            Some(project),
            LaunchRequest {
                scene: Some(scene),
                graphics_preset,
                ..Default::default()
            },
            Some(backend),
            runtime.as_deref(),
        )?;
        Ok(notice)
    }

    fn spawn(
        &mut self,
        path: &Path,
        working_dir: &Path,
        project: Option<&Path>,
        request: LaunchRequest,
        backend: Option<PlayBackend>,
        runtime: Option<&Path>,
    ) -> Result<()> {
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
        let mut command = Command::new(path);
        command
            .current_dir(working_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.env_remove("ZEPH_STREAMLINE_RUNTIME");
        match backend {
            Some(PlayBackend::NativeVulkan) if cfg!(windows) => {
                command.args(["--backend", "vulkan"]);
            }
            Some(PlayBackend::Direct3d12) => {
                command
                    .args(["--backend", "wgpu"])
                    .env("WGPU_BACKEND", "dx12");
            }
            _ => {}
        }
        if let Some(runtime) = runtime {
            command.env("ZEPH_STREAMLINE_RUNTIME", runtime);
        }
        command.arg("--project");
        match project {
            Some(project) => command.arg(project),
            None => command.arg(path.with_file_name("project.json")),
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(scene) = request.scene {
            command.args(["--scene", &scene]);
        }
        if let Some(frames) = request.frames {
            command.args(["--frames", &frames.to_string()]);
        }
        if request.graphics_preset != zeph_render::settings::GraphicsPreset::Project {
            command.args(["--graphics-preset", request.graphics_preset.as_str()]);
        }
        if request.mute {
            command.arg("--mute");
        }
        let child = command
            .spawn()
            .with_context(|| format!("Launch standalone player {}", path.display()))?;
        self.last = Some(PlayerInspection {
            path: path.to_path_buf(),
            pid: child.id(),
            state: State::Running,
            exit_code: None,
            error: None,
            project: project.map(Path::to_path_buf),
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
