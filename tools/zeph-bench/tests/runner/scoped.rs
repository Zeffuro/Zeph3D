use super::FRAME_GPU_SCOPE;
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

pub(super) fn add_stage_samples(receipt: &mut Value) {
    receipt["backend"] = json!("wgpu");
    receipt["graphics_api"] = json!("Vulkan");
    receipt["graphics_features"] = json!(["gpu_timing"]);
    receipt["build"] = json!({
        "profile": "release", "rustc": "rustc 1.99.1", "tracy": false, "git_revision": "a547b1b",
    });
    receipt["gpu_scope"] = json!(FRAME_GPU_SCOPE);
    receipt["warmup_frames"] = json!(1);
    receipt["measured_frames"] = json!(4);
    receipt["gpu_viewport_scope"] = json!("scene through composition");
    receipt["gpu_lighting_pass_names"] = json!(["directional_shadow", "tone_map", "bloom"]);
    receipt["gpu_lighting_pass_scopes"] = json!(["atlas draw with clears", "tone map", "extract"]);
    for (frame, sample) in receipt["samples"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        sample["frame"] = json!(frame);
        sample["cpu_update_ns"] = json!(frame);
        sample["gpu_viewport_ns"] = json!(if frame == 0 { 900 } else { frame * 10 });
        sample["gpu_lighting_pass_ns"] = json!([0, (frame - frame.min(1)) * 2, 0]);
        sample["gpu_lighting_pass_active"] = json!([false, true, true]);
        if frame > 0 {
            sample["present_complete_interval_ns"] = json!(16_000_000);
        }
    }
}

pub(super) fn exercise_scoped_benchmark(root: &Path, project: &Path, player: &Path) -> Result<()> {
    let route = root.join("route with spaces.json");
    fs::write(&route, b"fixed camera")?;
    let run = |scene: &str, output: &Path| {
        Command::new(env!("CARGO_BIN_EXE_zeph-bench"))
            .args(["scene", "--player"])
            .arg(player)
            .arg("--project")
            .arg(project)
            .args([
                "--scene",
                scene,
                "--backend",
                "wgpu",
                "--aa",
                "off",
                "--size",
                "960x600",
            ])
            .args(["--warmup", "1", "--frames", "4", "--camera-path"])
            .arg(&route)
            .args(["--ssao", "off", "--fog", "off", "--bloom", "authored"])
            .arg("--output")
            .arg(output)
            .output()
    };
    let receipt_path = root.join("scoped.json");
    let result = run("scoped", &receipt_path)?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let receipt: Value = serde_json::from_slice(&fs::read(&receipt_path)?)?;
    let timings = &receipt["timings"];
    assert_eq!(receipt["player_git_revision"], "a547b1b");
    assert_eq!(receipt["workload"]["graphics_api"], "Vulkan");
    assert_eq!(receipt["workload"]["ssao"], "off");
    assert_eq!(receipt["workload"]["fog"], "off");
    assert_eq!(receipt["workload"]["bloom"], "authored");
    assert_eq!(
        receipt["workload"]["graphics_features"],
        json!(["gpu_timing"])
    );
    assert_eq!(
        receipt["inputs"]["camera_path_blake3"],
        blake3::hash(b"fixed camera").to_hex().as_str()
    );
    assert_eq!(timings["samples"][0]["frame"], 1);
    assert_eq!(
        timings["samples"][0]["gpu_lighting_pass_active"],
        json!([false, true, true])
    );
    assert_eq!(timings["gpu_viewport_scope"], "scene through composition");
    assert_eq!(timings["stage_ns"]["gpu_viewport_ns"]["p99"], 40.0);
    assert_eq!(timings["stage_ns"]["cpu_update_ns"]["p50"], 2.0);
    assert_eq!(
        timings["stage_ns"]["present_complete_interval_ns"]["count"],
        4
    );
    assert_eq!(timings["lighting_pass_ns"]["tone_map"]["count"], 4);
    assert_eq!(timings["lighting_pass_ns"]["tone_map"]["p50"], 2.0);
    assert_eq!(timings["lighting_pass_ns"]["bloom"]["p99"], 0.0);
    assert!(
        timings["lighting_pass_ns"]
            .get("directional_shadow")
            .is_none()
    );
    for (scene, diagnostic) in [
        ("scoped-bad-mask", "invalid lighting pass samples"),
        ("scoped-bad-frame", "invalid benchmark frame index"),
    ] {
        let rejected_path = root.join(format!("{scene}.json"));
        let result = run(scene, &rejected_path)?;
        assert!(!result.status.success() && !rejected_path.exists());
        assert!(String::from_utf8_lossy(&result.stderr).contains(diagnostic));
    }
    let candidate = root.join("scoped-candidate.json");
    let compare = |receipt: &Value| -> Result<Output> {
        fs::write(&candidate, serde_json::to_vec(receipt)?)?;
        Ok(Command::new(env!("CARGO_BIN_EXE_zeph-bench"))
            .args(["compare", "--baseline"])
            .arg(&receipt_path)
            .arg("--candidate")
            .arg(&candidate)
            .output()?)
    };
    let mut other_revision = receipt.clone();
    other_revision["player_git_revision"] = json!("another revision");
    let result = compare(&other_revision)?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for (pointer, value, diagnostic) in [
        (
            "/inputs/camera_path_blake3",
            json!(blake3::hash(b"other route").to_hex().as_str()),
            "camera route fingerprints differ",
        ),
        (
            "/timings/gpu_viewport_scope",
            json!("an unrelated interval"),
            "timing scopes differ",
        ),
        (
            "/timings/lighting_pass_ns/tone_map/count",
            json!(3),
            "tone_map has an invalid sample count",
        ),
    ] {
        let mut modified = receipt.clone();
        *modified.pointer_mut(pointer).unwrap() = value;
        let result = compare(&modified)?;
        assert_eq!(result.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
    Ok(())
}
