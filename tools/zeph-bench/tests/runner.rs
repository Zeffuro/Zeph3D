use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode, Output};

use anyhow::{Result, ensure};
use serde_json::{Value, json};

const FRAME_GPU_SCOPE: &str = "Sum of recorded GPU frame pass intervals";
const DRIVER: &str = "fixture driver 1";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|argument| argument == "--project") {
        return fixture_player(&args);
    }
    exercise_benchmark().unwrap();
    ExitCode::SUCCESS
}

fn fixture_player(args: &[OsString]) -> ExitCode {
    let [
        project,
        directory,
        scene,
        id,
        backend,
        name,
        frames,
        count,
        timing,
        timings_json,
        output,
        rest @ ..,
    ] = args
    else {
        panic!("unexpected player arguments {args:?}")
    };
    assert_eq!(project, "--project");
    assert!(Path::new(directory).join("project.json").is_file());
    assert_eq!(scene, "--scene");
    assert_eq!(backend, "--backend");
    assert_eq!(
        name,
        if id == "headless-vulkan" {
            "vulkan"
        } else {
            "wgpu"
        }
    );
    assert_eq!(frames, "--frames");
    assert_eq!(count, "5");
    assert_eq!(timing, "--gpu-timing");
    assert_eq!(timings_json, "--timings-json");
    let msaa = id == "msaa" || id == "fallback-aa";
    let taa = matches!(id.to_str(), Some("taa" | "bad-scope-taa" | "fallback-taa"));
    let headless = rest
        .first()
        .is_some_and(|argument| argument == "--headless");
    let expected_aa = if taa {
        &["--aa", "taa"][..]
    } else if msaa {
        &["--aa", "msaa4x"][..]
    } else {
        &[]
    };
    assert_eq!(&rest[usize::from(headless)..], expected_aa);
    assert_eq!(
        headless,
        id == "headless"
            || id == "headless-vulkan"
            || id == "legacy-headless"
            || id == "bad-scope-headless"
            || msaa
            || taa
    );
    let mut samples = vec![
        json!({"cpu_ns": 100, "gpu_ns": 200.0}),
        json!({"cpu_ns": 2, "gpu_ns": 3.0}),
        json!({"cpu_ns": 4, "gpu_ns": 6.0}),
        json!({"cpu_ns": 6, "gpu_ns": 9.0}),
        json!({"cpu_ns": 8, "gpu_ns": 12.0}),
    ];
    if id == "short" {
        samples.pop();
    }
    if id == "negative-gpu" {
        samples[2]["gpu_ns"] = json!(-1.0);
    }
    let mut receipt = json!({
        "version": 1,
        "adapter": "fixture adapter",
        "width": 960,
        "height": 600,
        "samples": samples,
    });
    if headless && id != "legacy-headless" {
        receipt["mode"] = json!("headless");
        receipt["gpu_scope"] = if id == "bad-scope-headless" {
            json!("GPU timestamp interval for the draw pass only")
        } else if id == "taa" {
            json!("GPU interval across temporal frame commands")
        } else {
            json!(FRAME_GPU_SCOPE)
        };
    }
    if id == "msaa" {
        receipt["anti_aliasing"] = json!("msaa4x");
    }
    if matches!(id.to_str(), Some("taa" | "bad-scope-taa")) {
        receipt["anti_aliasing"] = json!("taa");
    }
    if id == "modern-presented" {
        receipt["mode"] = json!("presented");
        receipt["gpu_scope"] = json!(FRAME_GPU_SCOPE);
    }
    if id == "headless" || id == "headless-vulkan" || id == "modern-presented" {
        receipt["gpu_driver"] = json!(DRIVER);
        receipt["build"] = json!({"profile": "release", "rustc": "rustc 1.99.1", "tracy": false});
    }
    fs::write(output, serde_json::to_vec(&receipt).unwrap()).unwrap();
    if id == "failed" {
        ExitCode::from(7)
    } else {
        ExitCode::SUCCESS
    }
}

fn exercise_benchmark() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project with spaces");
    fs::create_dir(&project)?;
    let player = std::env::current_exe()?;
    fs::write(project.join("project.json"), b"benchmark fixture")?;
    let run = |scene: &str, output: &Path, backend: &str, headless: bool| -> Result<Output> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zeph-bench"));
        command
            .arg("scene")
            .arg("--player")
            .arg(&player)
            .arg("--project")
            .arg(&project)
            .arg("--scene")
            .arg(scene)
            .args([
                "--backend",
                backend,
                "--warmup",
                "1",
                "--frames",
                "4",
                "--output",
            ])
            .arg(output);
        if headless {
            command.arg("--headless");
        }
        if matches!(scene, "taa" | "bad-scope-taa" | "fallback-taa") {
            command.args(["--aa", "taa"]);
        } else if matches!(scene, "msaa" | "fallback-aa") {
            command.args(["--aa", "msaa4x"]);
        }
        Ok(command.output()?)
    };

    let output = root.path().join("receipt.json");
    let success = run("normal", &output, "wgpu", false)?;
    ensure!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let original = fs::read(&output)?;
    let receipt: Value = serde_json::from_slice(&original)?;
    assert_eq!(receipt["version"], 1);
    assert_eq!(receipt["workload"]["mode"], "presented");
    assert_eq!(receipt["workload"]["anti_aliasing"], "off");
    assert_eq!(receipt["workload"]["presented_frames"], 5);
    assert_eq!(receipt["workload"]["sample_frames"], 4);
    assert_eq!(receipt["timings"]["warmup_cpu_wall_sum_ns"], 100);
    assert_eq!(receipt["timings"]["cpu_ns"]["p50"], 4.0);
    assert_eq!(receipt["timings"]["cpu_ns"]["p95"], 8.0);
    assert_eq!(receipt["timings"]["cpu_ns"]["p99"], 8.0);
    assert_eq!(receipt["timings"]["gpu_ns"]["max"], 12.0);
    assert_eq!(
        receipt["timings"]["cpu_ns"]["population_stddev"],
        5_f64.sqrt()
    );
    let rows = receipt["timings"]["samples"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0], json!({"cpu_ns": 2, "gpu_ns": 3.0}));
    assert_eq!(rows[3], json!({"cpu_ns": 8, "gpu_ns": 12.0}));
    assert_eq!(receipt["machine"]["os"], std::env::consts::OS);
    assert_eq!(receipt["machine"]["arch"], std::env::consts::ARCH);
    assert_eq!(
        receipt["inputs"]["project_blake3"],
        blake3::hash(b"benchmark fixture").to_hex().as_str()
    );
    assert!(!run("normal", &output, "wgpu", false)?.status.success());
    assert_eq!(fs::read(&output)?, original);

    let headless_output = root.path().join("headless.json");
    let success = run("headless", &headless_output, "wgpu", true)?;
    ensure!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let headless: Value = serde_json::from_slice(&fs::read(headless_output)?)?;
    assert_eq!(headless["workload"]["mode"], "headless");
    let msaa_output = root.path().join("msaa.json");
    let success = run("msaa", &msaa_output, "wgpu", true)?;
    ensure!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let msaa: Value = serde_json::from_slice(&fs::read(msaa_output)?)?;
    assert_eq!(msaa["workload"]["anti_aliasing"], "msaa4x");
    let taa_output = root.path().join("taa.json");
    let success = run("taa", &taa_output, "wgpu", true)?;
    ensure!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let taa: Value = serde_json::from_slice(&fs::read(taa_output)?)?;
    assert_eq!(taa["workload"]["anti_aliasing"], "taa");
    assert_eq!(
        taa["timings"]["gpu_scope"],
        "GPU interval across temporal frame commands"
    );
    assert_eq!(headless["workload"]["headless_frames"], 5);
    assert!(headless["workload"].get("presented_frames").is_none());
    assert_eq!(headless["timings"]["gpu_scope"], FRAME_GPU_SCOPE);
    assert_eq!(headless["workload"]["gpu_driver"], DRIVER);
    assert_eq!(
        headless["workload"]["build"],
        json!({"profile": "release", "rustc": "rustc 1.99.1", "tracy": false})
    );
    assert!(
        headless["timings"]["cpu_scope"]
            .as_str()
            .unwrap()
            .contains("query completion")
    );

    let vulkan_output = root.path().join("headless-vulkan.json");
    let success = run("headless-vulkan", &vulkan_output, "vulkan", true)?;
    ensure!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let vulkan: Value = serde_json::from_slice(&fs::read(vulkan_output)?)?;
    assert_eq!(vulkan["workload"]["backend"], "vulkan");
    assert_eq!(vulkan["workload"]["mode"], "headless");
    assert_eq!(vulkan["workload"]["headless_frames"], 5);

    let presented_output = root.path().join("modern-presented.json");
    let success = run("modern-presented", &presented_output, "wgpu", false)?;
    ensure!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let presented: Value = serde_json::from_slice(&fs::read(presented_output)?)?;
    assert_eq!(presented["workload"]["mode"], "presented");
    assert_eq!(presented["timings"]["gpu_scope"], FRAME_GPU_SCOPE);
    assert_eq!(presented["workload"]["gpu_driver"], DRIVER);
    assert_eq!(
        presented["workload"]["build"],
        headless["workload"]["build"]
    );

    for (scene, backend, headless, diagnostic) in [
        (
            "fallback-aa",
            "wgpu",
            true,
            "player reported AA off, expected msaa4x",
        ),
        (
            "bad-scope-taa",
            "wgpu",
            true,
            "unsupported player GPU timing scope",
        ),
        (
            "fallback-taa",
            "wgpu",
            true,
            "player reported AA off, expected taa",
        ),
        ("taa", "vulkan", true, "--aa taa requires --backend wgpu"),
        ("short", "wgpu", false, "expected 5 presented frames"),
        ("failed", "wgpu", false, "player failed with"),
        (
            "negative-gpu",
            "wgpu",
            false,
            "invalid GPU time at presented frame 3",
        ),
        (
            "legacy-headless",
            "wgpu",
            true,
            "reported presented timings, expected headless",
        ),
        (
            "bad-scope-headless",
            "wgpu",
            true,
            "unsupported player GPU timing scope",
        ),
    ] {
        let output = root.path().join(format!("rejected-{scene}.json"));
        let failed = run(scene, &output, backend, headless)?;
        assert!(!failed.status.success());
        assert!(!output.exists());
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(stderr.contains(diagnostic), "{scene}: {stderr}");
    }
    exercise_comparison(root.path(), receipt, headless, vulkan)
}

fn exercise_comparison(
    root: &Path,
    mut receipt: Value,
    mut headless: Value,
    mut vulkan: Value,
) -> Result<()> {
    let baseline_path = root.join("baseline.json");
    let candidate_path = root.join("candidate.json");
    let compare = |baseline: &Value, candidate: &Value, code, diagnostic| -> Result<()> {
        fs::write(&baseline_path, serde_json::to_vec(baseline)?)?;
        fs::write(&candidate_path, serde_json::to_vec(candidate)?)?;
        let output = Command::new(env!("CARGO_BIN_EXE_zeph-bench"))
            .args(["compare", "--baseline"])
            .arg(&baseline_path)
            .arg("--candidate")
            .arg(&candidate_path)
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{stdout}\n{stderr}");
        assert!(
            if code == 1 {
                stderr.contains(diagnostic)
            } else {
                stdout.contains(diagnostic)
            },
            "{stdout}\n{stderr}"
        );
        if code != 1 {
            for name in [
                "CPU p50", "CPU p95", "CPU p99", "GPU p50", "GPU p95", "GPU p99",
            ] {
                assert!(stdout.contains(name), "{stdout}");
            }
        }
        Ok(())
    };

    receipt["workload"].as_object_mut().unwrap().remove("mode");
    headless["workload"]["scene"] = receipt["workload"]["scene"].clone();
    vulkan["workload"]["scene"] = headless["workload"]["scene"].clone();
    compare(&headless, &headless, 0, "Regression gate pass")?;
    compare(&vulkan, &vulkan, 0, "Regression gate pass")?;
    compare(&headless, &vulkan, 1, "workloads differ")?;
    let mut matching_build = receipt.clone();
    matching_build["workload"]["gpu_driver"] = headless["workload"]["gpu_driver"].clone();
    matching_build["workload"]["build"] = headless["workload"]["build"].clone();
    compare(&matching_build, &headless, 1, "workloads differ")?;
    compare(&receipt, &matching_build, 1, "GPU drivers differ")?;
    for (field, value, diagnostic) in [
        (
            "/workload/anti_aliasing",
            json!("msaa4x"),
            "anti-aliasing settings differ",
        ),
        (
            "/workload/gpu_driver",
            json!("fixture driver 2"),
            "GPU drivers differ",
        ),
        (
            "/workload/build/profile",
            json!("dev"),
            "player build metadata differs",
        ),
        (
            "/workload/build/rustc",
            json!("rustc 1.99.2"),
            "player build metadata differs",
        ),
        (
            "/workload/build/tracy",
            json!(true),
            "player build metadata differs",
        ),
        (
            "/workload/build",
            Value::Null,
            "player build metadata differs",
        ),
        (
            "/machine/power_mode",
            json!("different power mode"),
            "power modes differ",
        ),
    ] {
        let mut candidate = headless.clone();
        *candidate.pointer_mut(field).unwrap() = value;
        compare(&headless, &candidate, 1, diagnostic)?;
    }

    receipt["machine"]
        .as_object_mut()
        .unwrap()
        .remove("power_mode");
    let mut candidate = receipt.clone();
    candidate["workload"]["mode"] = json!("presented");
    receipt["workload"]
        .as_object_mut()
        .unwrap()
        .remove("anti_aliasing");
    candidate["inputs"]["player_blake3"] =
        json!(blake3::hash(b"different player").to_hex().as_str());
    candidate["inputs"]["source"] = json!("candidate commit");
    compare(&receipt, &candidate, 0, "Regression gate pass")?;

    let mut fast = receipt.clone();
    set_samples(&mut receipt, [100; 4], [10.0; 4]);
    set_samples(&mut fast, [98; 4], [9.0; 4]);
    compare(&receipt, &fast, 0, "Regression gate pass")?;
    set_samples(&mut candidate, [105; 4], [10.0; 4]);
    compare(&receipt, &candidate, 0, "Regression gate investigate")?;
    set_samples(&mut candidate, [100; 4], [10.0, 10.0, 10.0, 10.8]);
    compare(&receipt, &candidate, 2, "Regression gate fail")?;
    set_samples(&mut candidate, [100; 4], [10.0, 10.0, 10.0, 10.7999]);
    compare(&receipt, &candidate, 0, "Regression gate investigate")?;

    let mut zero = receipt.clone();
    set_samples(&mut zero, [100; 4], [0.0; 4]);
    compare(&zero, &zero, 0, "Regression gate pass")?;
    compare(
        &zero,
        &receipt,
        2,
        "increase from zero, percentage undefined",
    )?;

    let mut changed = |key: &str, value, diagnostic| -> Result<()> {
        candidate = receipt.clone();
        *candidate.pointer_mut(key).unwrap() = value;
        compare(&receipt, &candidate, 1, diagnostic)
    };
    changed(
        "/machine/os_build_or_kernel",
        json!("different OS build"),
        "machine metadata differs",
    )?;
    changed("/workload/width", json!(1280), "workloads differ")?;
    changed(
        "/inputs/project_blake3",
        json!(blake3::hash(b"different project").to_hex().as_str()),
        "project fingerprints differ",
    )?;
    changed(
        "/inputs/assets",
        json!([{"path": "assets/mesh/a.zasset", "blake3": blake3::hash(b"new asset").to_hex().as_str()}]),
        "asset fingerprints differ",
    )?;
    changed(
        "/timings/gpu_scope",
        json!(FRAME_GPU_SCOPE),
        "timing scopes differ",
    )?;
    changed("/timings/samples", json!([]), "sample count does not match")?;
    changed(
        "/timings/samples/0/gpu_ns",
        json!(-10.0),
        "invalid benchmark GPU sample",
    )?;
    changed(
        "/timings/cpu_ns/p95",
        json!(90.0),
        "benchmark p95 does not match the recorded samples",
    )?;
    changed("/version", json!(2), "unsupported receipt version")?;
    Ok(())
}

fn set_samples(receipt: &mut Value, cpu: [u64; 4], gpu: [f64; 4]) {
    receipt["timings"]["samples"] = json!(
        cpu.into_iter()
            .zip(gpu)
            .map(|(cpu_ns, gpu_ns)| json!({ "cpu_ns": cpu_ns, "gpu_ns": gpu_ns }))
            .collect::<Vec<_>>()
    );
    for (name, mut values) in [("cpu_ns", cpu.map(|value| value as f64)), ("gpu_ns", gpu)] {
        values.sort_unstable_by(f64::total_cmp);
        let mean = values.iter().sum::<f64>() / 4.0;
        let variance = values
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / 4.0;
        receipt["timings"][name] = json!({
            "mean": mean,
            "population_stddev": variance.sqrt(),
            "min": values[0],
            "p50": values[1],
            "p95": values[3],
            "p99": values[3],
            "max": values[3],
        });
    }
}
