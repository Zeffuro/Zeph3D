use super::*;

#[test]
fn reflex_modes_require_a_window_when_enabled() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    assert_eq!(
        parse(&["--reflex", "boost"])?.unwrap().reflex,
        ReflexMode::Boost
    );
    assert!(parse(&["--reflex", "on", "--capture", "frame.png"]).is_err());
    assert!(parse(&["--reflex", "off", "--reflex", "off"]).is_err());
    Ok(())
}

#[test]
fn frame_generation_is_opt_in_for_windowed_rendering() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    assert!(!parse(&[])?.unwrap().frame_generation);
    assert!(
        parse(&["--frame-generation", "on"])?
            .unwrap()
            .frame_generation
    );
    assert!(parse(&["--frame-generation", "auto"]).is_err());
    assert!(parse(&["--frame-generation", "on", "--capture", "frame.png"]).is_err());
    assert!(parse(&["--frame-generation", "off", "--frame-generation", "on"]).is_err());
    Ok(())
}

#[test]
fn upscaling_launch_override_keeps_persisted_upscaling() -> Result<()> {
    let preferences = tempfile::NamedTempFile::new()?;
    let project = Project::read_manifest(
        include_bytes!("../../../../projects/showcase/project.json").as_slice(),
    )?;
    for (mode, saved) in [
        (
            Upscaling::DlssQuality,
            br#"{"upscaling":"dlss_quality"}"#.as_slice(),
        ),
        (
            Upscaling::FsrQuality,
            br#"{"upscaling":"fsr_quality"}"#.as_slice(),
        ),
    ] {
        std::fs::write(preferences.path(), saved)?;
        let mut args = Args::parse(
            [
                OsString::from("--player-settings"),
                preferences.path().into(),
                OsString::from("--upscaling"),
                OsString::from("off"),
            ]
            .into_iter(),
        )?
        .unwrap();
        args.resolve_settings(&project)?;
        assert_eq!(args.user_settings.upscaling, Some(mode));
        assert_eq!(args.upscaling(), Upscaling::Off);
        assert_eq!(std::fs::read(preferences.path())?, saved);
    }
    for mode in ["dlss-quality", "fsr-quality"] {
        let capture = ["--upscaling", mode, "--capture", "frame.png"];
        assert!(Args::parse(capture.into_iter().map(OsString::from)).is_err());
    }
    Ok(())
}

#[test]
fn camera_path_accepts_fixed_frame_windows_and_headless_timing() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let window = [
        "--camera-path",
        "route.json",
        "--scene",
        "hierarchy",
        "--frames",
        "601",
    ];
    let args = parse(&window)?.unwrap();
    assert_eq!(args.camera_path, Some(PathBuf::from("route.json")));
    assert_eq!(args.frames.map(NonZeroU32::get), Some(601));
    assert!(!args.headless);
    let headless = [
        "--headless",
        "--gpu-timing",
        "--timings-json",
        "timing.json",
    ];
    assert!(
        parse(&[window.as_slice(), &headless].concat())?
            .unwrap()
            .headless
    );
    Ok(())
}

#[test]
fn windowed_camera_path_requires_one_running_scene_and_a_frame_count() {
    let reject = |options: &[&str]| {
        let args = ["--camera-path", "route.json"]
            .into_iter()
            .chain(options.iter().copied());
        let error = Args::parse(args.map(OsString::from))
            .err()
            .expect("reject conflicting window route options");
        assert!(error.to_string().contains("windowed --camera-path"));
    };
    reject(&["--scene", "hierarchy"]);
    reject(&["--frames", "601"]);
    let window = ["--scene", "hierarchy", "--frames", "601"];
    for conflict in [
        &["--paused"][..],
        &["--smoke-all"],
        &["--list-scenes"],
        &["--capture", "frame.png"],
        &["--input-replay", "input.json"],
        &["--record-action-replay", "input.json"],
    ] {
        reject(&[window.as_slice(), conflict].concat());
    }
}

#[test]
fn project_profile_and_saved_settings_resolve_before_launch() -> Result<()> {
    use zeph_render::settings::{SceneEffect, SettingsSource};

    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let mut manifest: serde_json::Value =
        serde_json::from_slice(include_bytes!("../../../../projects/showcase/project.json"))?;
    manifest["settings"] = serde_json::json!({
        "window_mode": "borderless",
        "resolution": {"width": 1280, "height": 720},
        "anti_aliasing": "fxaa",
        "fog": "off",
        "ambient_occlusion": "off",
    });
    let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let profile_file = tempfile::NamedTempFile::new()?;
    let profile = br#"{"anti_aliasing":"msaa4x","fog":"authored","bloom":"authored"}"#;
    std::fs::write(profile_file.path(), profile)?;
    let user_file = tempfile::NamedTempFile::new()?;
    let saved = br#"{"anti_aliasing":"taa","bloom":"off"}"#;
    std::fs::write(user_file.path(), saved)?;
    let file_name = user_file.path().to_str().unwrap();
    let mut args = parse(&[
        "--settings-profile",
        profile_file.path().to_str().unwrap(),
        "--player-settings",
        file_name,
        "--aa",
        "off",
        "--size",
        "960x600",
        "--window-mode",
        "windowed",
    ])?
    .unwrap();
    args.resolve_settings(&project)?;
    let settings = args.runtime_settings.unwrap();
    assert_eq!(args.window_mode(), WindowMode::Windowed);
    assert_eq!(
        args.render_size,
        Some(Extent {
            width: 960,
            height: 600
        })
    );
    assert_eq!(settings.anti_aliasing.value, AntiAliasing::Off);
    assert_eq!(settings.anti_aliasing.source, SettingsSource::Launch);
    assert_eq!(settings.fog.value, SceneEffect::Authored);
    assert_eq!(settings.fog.source, SettingsSource::Profile);
    assert_eq!(settings.ambient_occlusion.source, SettingsSource::Project);
    assert_eq!(settings.bloom.source, SettingsSource::User);
    assert_eq!(settings.bloom.value, SceneEffect::Off);
    let reset = args.settings_for_user(&project, &SettingsPatch::default());
    assert_eq!(reset.bloom.source, SettingsSource::Profile);
    assert_eq!(reset.bloom.value, SceneEffect::Authored);
    assert_eq!(std::fs::read(user_file.path())?, saved);
    assert_eq!(std::fs::read(profile_file.path())?, profile);
    assert!(parse(&["--ssao", "true"]).is_err());
    assert!(parse(&["--window-mode", "exclusive"]).is_err());
    assert!(parse(&["--settings-profile", "a", "--settings-profile", "b"]).is_err());

    let mut args = parse(&["--player-settings", file_name, "--backend", "vulkan"])?.unwrap();
    assert!(args.resolve_settings(&project).is_err());
    Ok(())
}

#[test]
fn custom_size_is_available_for_windows_and_headless_timing() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let expected = Some(Extent {
        width: 2560,
        height: 1377,
    });
    assert_eq!(
        parse(&["--size", "2560x1377"])?.unwrap().render_size,
        expected
    );
    assert_eq!(
        parse(&[
            "--headless",
            "--scene",
            "cube",
            "--frames",
            "1",
            "--gpu-timing",
            "--timings-json",
            "timing.json",
            "--size",
            "2560x1377"
        ])?
        .unwrap()
        .render_size,
        expected,
    );
    assert!(parse(&["--capture", "frame.png", "--size", "2560x1377"]).is_err());
    assert!(parse(&["--size", "4097x600"]).is_err());
    Ok(())
}

#[test]
fn animation_events_require_a_scene_and_bounded_tick_count() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    for (ticks, expected) in [("0", 0), ("36000", 36_000)] {
        let args = parse(&[
            "--project",
            "project.json",
            "--animation-events",
            ticks,
            "--scene",
            "signal-arm",
        ])?
        .unwrap();
        assert_eq!(args.animation_events, Some(expected));
        assert_eq!(args.project, PathBuf::from("project.json"));
        assert_eq!(args.scene.as_deref(), Some("signal-arm"));
    }
    assert!(parse(&["--animation-events", "0"]).is_err());
    assert!(parse(&["--scene", "signal-arm", "--animation-events"]).is_err());
    for ticks in ["-1", "36001", "1.5"] {
        assert!(parse(&["--scene", "signal-arm", "--animation-events", ticks]).is_err());
    }
    Ok(())
}

#[test]
fn animation_events_reject_other_modes_and_their_options() {
    let flags = ["--scene", "signal-arm", "--animation-events", "4"];
    for conflict in [
        &["--list-scenes"][..],
        &["--check-project"],
        &["--smoke-all"],
        &["--headless"],
        &["--paused"],
        &["--mute"],
        &["--frames", "2"],
        &["--input-replay", "events.json"],
        &["--ui-settings", "settings.json"],
        &["--capture", "image.png"],
        &["--capture-all", "out"],
        &["--capture-audio", "sound.wav"],
        &["--capture-tick", "0"],
        &["--gpu-timing"],
        &["--timings-json", "timings.json"],
        &["--backend", "wgpu"],
        &["--aa", "off"],
        &["--animation-events", "2"],
    ] {
        for arguments in [[flags.as_slice(), conflict], [conflict, flags.as_slice()]] {
            let result = Args::parse(arguments.into_iter().flatten().map(OsString::from));
            assert!(result.is_err(), "accepted {}", conflict[0]);
        }
    }
}

#[test]
fn foliage_density_settings_are_typed_and_require_rendering() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let capture = parse(&["--capture", "frame.png", "--foliage-density", "full"])?.unwrap();
    assert_eq!(
        capture.launch_settings.foliage_density,
        Some(zeph_render::settings::FoliageDensityMode::Full)
    );
    assert!(parse(&["--foliage-density", "reduced"]).is_err());
    assert!(parse(&["--foliage-density", "full", "--foliage-density", "authored"]).is_err());
    assert!(parse(&["--check-project", "--foliage-density", "full"]).is_err());
    Ok(())
}

#[test]
fn anti_aliasing_requires_a_rendered_scene() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let capture = parse(&["--capture", "frame.png", "--aa", "msaa4x"])?.unwrap();
    assert_eq!(
        capture.graphics.anti_aliasing,
        zeph_rhi::AntiAliasing::Msaa4x
    );
    let capture = parse(&["--capture", "frame.png", "--aa", "fxaa"])?.unwrap();
    assert_eq!(capture.graphics.anti_aliasing, zeph_rhi::AntiAliasing::Fxaa);
    assert!(parse(&["--aa", "msaa8x"]).is_err());
    assert!(parse(&["--aa", "off", "--aa", "msaa4x"]).is_err());
    assert!(parse(&["--check-project", "--aa", "msaa4x"]).is_err());
    Ok(())
}

#[test]
fn temporal_aa_selects_wgpu_and_rejects_incompatible_paths() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    for flags in [
        &["--aa", "taa"][..],
        &["--capture", "frame.png", "--aa", "taa"],
        &[
            "--backend",
            "wgpu",
            "--aa",
            "taa",
            "--frames",
            "8",
            "--gpu-timing",
        ],
        &[
            "--headless",
            "--scene",
            "hierarchy",
            "--frames",
            "8",
            "--gpu-timing",
            "--timings-json",
            "run.json",
            "--aa",
            "taa",
        ],
    ] {
        let args = parse(flags)?.unwrap();
        assert!(matches!(args.backend, Backend::Wgpu));
        assert_eq!(args.graphics.anti_aliasing, AntiAliasing::Taa);
    }
    for flags in [
        &["--backend", "vulkan", "--aa", "taa"][..],
        &["--aa", "taa", "--capture", "frame.png", "--gpu-timing"],
        &["--aa", "taa", "--capture-all", "frames", "--gpu-timing"],
    ] {
        assert!(parse(flags).is_err());
    }
    Ok(())
}

#[test]
fn headless_benchmark_defaults_to_wgpu_and_requires_timing_output() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let flags = [
        "--headless",
        "--scene",
        "cube",
        "--frames",
        "2",
        "--gpu-timing",
        "--timings-json",
        "run.json",
    ];
    let args = parse(&flags)?.unwrap();
    assert!(args.headless && matches!(args.backend, Backend::Wgpu));
    let vulkan = parse(&[flags.as_slice(), &["--backend", "vulkan"]].concat())?.unwrap();
    assert!(vulkan.headless && matches!(vulkan.backend, Backend::Vulkan));
    assert!(parse(&flags[..5]).is_err());
    for conflicts in [
        &["--smoke-all"][..],
        &["--list-scenes"],
        &["--paused"],
        &["--capture", "frame.png"],
    ] {
        let args = flags.iter().copied().chain(conflicts.iter().copied());
        assert!(Args::parse(args.map(OsString::from)).is_err());
    }
    Ok(())
}

#[test]
fn lighting_capture_accepts_valid_options_and_bounds_exposure() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let args = parse(&[
        "--capture",
        "hdr.png",
        "--scene",
        "hdr-lighting",
        "--gpu-timing",
        "--lighting-view",
        "shadow",
        "--environment",
        "courtyard",
        "--exposure",
        "-2.5",
    ])?
    .unwrap();
    assert!(args.graphics.gpu_timing);
    assert_eq!(args.lighting.view, Some(LightingView::Shadow));
    assert_eq!(
        args.lighting.environment,
        Some(LightingEnvironment::Courtyard)
    );
    assert_eq!(args.lighting.exposure_ev, Some(-2.5));
    assert!(parse(&["--exposure", "NaN"]).is_err());
    assert!(parse(&["--exposure", "8.5"]).is_err());
    assert!(parse(&["--check-project", "--lighting-view", "normals"]).is_err());
    assert!(parse(&["--capture-all", "out", "--gpu-timing"]).is_err());
    Ok(())
}

#[test]
fn gameplay_module_requires_a_debug_feature_and_explicit_scene() {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let flags = [
        "--scene",
        "gameplay-reload",
        "--gameplay-module",
        "module.dll",
    ];
    assert_eq!(
        parse(&flags).is_ok(),
        cfg!(all(feature = "gameplay-reload", debug_assertions))
    );
    assert!(parse(&["--gameplay-module", "module.dll"]).is_err());
    assert!(parse(&["--scene", "cube", "--gameplay-module", "module.dll"]).is_err());
    assert!(parse(&flags[..3]).is_err());
    for extra in [
        &["--list-scenes"][..],
        &["--capture-audio", "sound.wav"],
        &["--capture-all", "out"],
        &["--gameplay-module", "other.dll"],
    ] {
        assert!(parse(&[flags.as_slice(), extra].concat()).is_err());
    }
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    {
        let args = parse(&[flags.as_slice(), &["--capture", "scene.png"]].concat())
            .unwrap()
            .unwrap();
        assert_eq!(
            args.gameplay_path("gameplay-reload"),
            Some(std::path::Path::new("module.dll"))
        );
        assert_eq!(args.gameplay_path("cube"), None);
    }
}

#[test]
fn smoke_frames_default_per_scene_and_allow_an_explicit_count() -> Result<()> {
    let default = Args::parse(["--smoke-all"].into_iter().map(OsString::from))?.unwrap();
    assert_eq!(default.frames.map(NonZeroU32::get), Some(12));
    let explicit = Args::parse(
        ["--smoke-all", "--frames", "3"]
            .into_iter()
            .map(OsString::from),
    )?
    .unwrap();
    assert_eq!(explicit.frames.map(NonZeroU32::get), Some(3));
    for flags in [
        ["--smoke-all", "--check-project"],
        ["--check-project", "--validation"],
        ["--smoke-all", "--list-scenes"],
    ] {
        assert!(Args::parse(flags.into_iter().map(OsString::from)).is_err());
    }
    assert!(
        Args::parse(
            ["--smoke-all", "--timings-json", "run.json"]
                .into_iter()
                .map(OsString::from)
        )
        .is_err()
    );
    assert!(
        Args::parse(
            ["--check-project", "--backend", "wgpu"]
                .into_iter()
                .map(OsString::from)
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn headless_capture_has_separate_timing_and_backend_options() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let args = parse(&["--capture", "hybrid.png", "--capture-tick", "45", "--ascii"])?.unwrap();
    assert!(matches!(args.capture, Some(Capture::Scene(_))));
    assert!(matches!(args.backend, Backend::Wgpu));
    assert_eq!(args.capture_tick, Some(45));
    assert_eq!(args.ascii, Some(ascii::Source::Color));
    for flags in [
        &["--backend", "vulkan", "--capture", "image.png", "--ascii"][..],
        &["--capture-all", "out", "--overview", "--backend", "vulkan"],
        &[
            "--capture",
            "image.png",
            "--gpu-timing",
            "--scene",
            "hdr-lighting",
            "--backend",
            "vulkan",
        ],
    ] {
        assert!(matches!(parse(flags)?.unwrap().backend, Backend::Vulkan));
    }
    assert!(parse(&["--capture", "image.png", "--frames", "2"]).is_err());
    assert!(parse(&["--capture-all", "out", "--scene", "cube"]).is_err());
    assert!(parse(&["--overview"]).is_err());
    assert!(parse(&["--capture", "image.png", "--overview"]).is_err());
    let overview = parse(&["--capture-all", "out", "--overview"])?.unwrap();
    assert!(overview.overview && matches!(overview.backend, Backend::Wgpu));
    Ok(())
}

#[test]
fn live_ascii_selects_wgpu_and_accepts_presented_timing() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let args = parse(&[
        "--ascii",
        "--frames",
        "8",
        "--gpu-timing",
        "--timings-json",
        "ascii.json",
    ])?
    .unwrap();
    assert!(args.ascii == Some(ascii::Source::Color) && matches!(args.backend, Backend::Wgpu));
    assert!(args.graphics.gpu_timing);
    let native = parse(&["--ascii", "--backend", "vulkan"])?.unwrap();
    assert!(
        native.ascii == Some(ascii::Source::Color) && matches!(native.backend, Backend::Vulkan)
    );
    assert!(parse(&["--ascii", "--aa", "taa"]).is_err());
    assert!(parse(&["--ascii", "--list-scenes"]).is_err());
    assert!(parse(&["--ascii", "--check-project"]).is_err());
    assert!(
        parse(&[
            "--ascii",
            "--scene",
            "hybrid",
            "--input-replay",
            "input.json"
        ])
        .is_err()
    );
    Ok(())
}

#[test]
fn depth_ascii_accepts_spatial_playback_and_image_capture() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    for args in [
        &["--ascii-depth", "--backend", "vulkan", "--aa", "msaa4x"][..],
        &["--ascii-depth", "--capture", "depth.png", "--aa", "fxaa"],
    ] {
        assert_eq!(parse(args)?.unwrap().ascii, Some(ascii::Source::Depth));
    }
    assert!(parse(&["--ascii-depth", "--capture", "depth.png", "--aa", "taa"]).is_err());
    assert!(parse(&["--ascii-depth", "--capture", "depth.png", "--gpu-timing"]).is_err());
    assert!(
        parse(&[
            "--ascii-depth",
            "--scene",
            "spatial-audio",
            "--capture-audio",
            "sound.wav"
        ])
        .is_err()
    );
    Ok(())
}

#[test]
fn audio_capture_is_separate_from_graphics_and_live_playback() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let flags = ["--scene", "spatial-audio", "--capture-audio", "sound.WAV"];
    assert!(matches!(
        parse(&flags)?.unwrap().capture,
        Some(Capture::Audio(_))
    ));
    for extra in [
        &["--capture", "image.png"][..],
        &["--frames", "2"],
        &["--backend", "wgpu"],
        &["--capture-tick", "1"],
        &["--overview"],
        &["--validation"],
    ] {
        assert!(parse(&[flags.as_slice(), extra].concat()).is_err());
    }
    assert!(parse(&["--capture-audio", "sound.wav"]).is_err());
    assert!(parse(&["--scene", "spatial-audio", "--capture-audio", "sound.ogg"]).is_err());
    assert!(parse(&["--scene", "spatial-audio"])?.unwrap().live_audio());
    for disabled in [
        &["--mute"][..],
        &["--frames", "2"],
        &["--gpu-timing"],
        &["--smoke-all"],
    ] {
        assert!(!parse(disabled)?.unwrap().live_audio());
    }
    Ok(())
}

#[test]
fn image_capture_accepts_explicit_dimensions_with_bounded_ascii_cells() -> Result<()> {
    let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
    let args = parse(&["--capture", "frame.png", "--capture-size", "1920x1080"])?.unwrap();
    assert_eq!(
        args.capture_size,
        Some(Extent {
            width: 1920,
            height: 1080
        })
    );
    assert!(parse(&["--capture-size", "1920x1080"]).is_err());
    assert!(parse(&["--capture", "frame.png", "--capture-size", "4097x1080"]).is_err());
    assert!(
        parse(&[
            "--capture",
            "frame.png",
            "--ascii",
            "--capture-size",
            "7x10"
        ])
        .is_err()
    );
    Ok(())
}
