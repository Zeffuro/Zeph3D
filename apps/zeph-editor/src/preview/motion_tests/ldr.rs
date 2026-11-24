use super::*;
use zeph_render::editing::{EditCommand, EditSession};

#[test]
fn textured_skin_motion_reports_covered_vertices_and_reseeds_after_fallback() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("textured-signal-arm"))?;
    let mut preview = ScenePreview::new(Target {
        supports_motion: true,
        supports_ldr_motion: true,
        ..Default::default()
    });
    preview.select(&project, index)?;
    preview.set_motion_mode(Some(MotionMode::Vectors));
    let Draw::LdrMotion {
        attempted_continuity: false,
        moving_vertices: 0,
        covered_vertices,
        first_instance: None,
    } = preview.render(&project, index)?
    else {
        anyhow::bail!("the skinned frame must seed textured LDR motion");
    };
    let report = preview.motion_report().unwrap();
    assert!(!report.continuous && covered_vertices > 0);
    assert_eq!(report.vertices, covered_vertices);
    assert_eq!(report.indexed_candidates, None);
    assert_eq!(report.indexed_template_indices, None);
    preview.step()?;
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::LdrMotion { attempted_continuity: true, moving_vertices, .. }
            if moving_vertices > 0
    ));
    assert!(preview.motion_report().unwrap().continuous);

    preview.target.supports_ldr_motion = false;
    preview.step()?;
    assert!(matches!(preview.render(&project, index)?, Draw::Color(_)));
    assert!(preview.motion_report().is_none());
    preview.target.supports_ldr_motion = true;
    assert!(matches!(
        preview.render(&project, index)?,
        Draw::LdrMotion {
            attempted_continuity: false,
            moving_vertices: 0,
            ..
        }
    ));
    preview.set_motion_mode(None);
    assert!(matches!(preview.render(&project, index)?, Draw::Color(_)));
    assert!(preview.motion_report().is_none());
    Ok(())
}

#[test]
fn indexed_ldr_motion_reports_batches_and_accepted_history() -> Result<()> {
    let mut session =
        EditSession::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    session.execute(EditCommand::SetEntityHdr {
        scene: "moving-indexed-hdr".into(),
        hdr: None,
    })?;
    let project = session.project();
    let mut preview = ScenePreview::new(Target {
        supports_ldr_motion: true,
        supports_temporal: true,
        ..Default::default()
    });
    for (scene, candidates, moving) in [
        ("indexed-textured-materials", 16_384, false),
        ("moving-indexed-hdr", 16, true),
    ] {
        let index = project.scene_index(Some(scene))?;
        preview.select(project, index)?;
        preview.set_motion_mode(Some(MotionMode::Vectors));
        let Draw::LdrMotion {
            attempted_continuity: false,
            first_instance: Some(initial),
            ..
        } = preview.render(project, index)?
        else {
            anyhow::bail!("the indexed frame must seed LDR motion");
        };
        let report = preview.motion_report().unwrap();
        assert!(!report.continuous);
        assert_eq!(report.vertices, 0);
        assert_eq!(report.indexed_candidates, Some(candidates));
        assert!(
            report
                .indexed_template_indices
                .is_some_and(|count| count > 0)
        );

        preview.step()?;
        preview.target.reset_ldr_continuity = true;
        assert!(matches!(
            preview.render(project, index)?,
            Draw::LdrMotion { attempted_continuity: true, first_instance: Some(current), .. }
                if (current != initial) == moving
        ));
        assert!(!preview.motion_report().unwrap().continuous);
        preview.render(project, index)?;
        assert!(preview.motion_report().unwrap().continuous);

        preview.target.supports_ldr_motion = false;
        assert!(matches!(preview.render(project, index)?, Draw::Color(_)));
        assert!(preview.motion_report().is_none());
        preview.target.supports_ldr_motion = true;
        assert!(matches!(
            preview.render(project, index)?,
            Draw::LdrMotion {
                attempted_continuity: false,
                ..
            }
        ));
        preview.reset_motion_history();
        assert!(matches!(
            preview.render(project, index)?,
            Draw::LdrMotion {
                attempted_continuity: false,
                ..
            }
        ));
        assert!(!preview.motion_report().unwrap().continuous);
        preview.set_motion_mode(Some(MotionMode::Temporal));
        assert!(matches!(
            preview.render(project, index)?,
            Draw::Temporal { .. }
        ));
        assert!(preview.motion_report().is_none());
        assert_eq!(preview.temporal_samples(), Some(1));
        preview.set_motion_mode(Some(MotionMode::Vectors));
        assert!(matches!(
            preview.render(project, index)?,
            Draw::LdrMotion {
                attempted_continuity: false,
                ..
            }
        ));
        assert_eq!(preview.temporal_samples(), None);
    }
    Ok(())
}
