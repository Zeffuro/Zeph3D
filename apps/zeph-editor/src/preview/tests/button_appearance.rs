use zeph_asset::AssetId;
use zeph_render::editing::RuntimeUiEdit;
use zeph_ui::{ButtonFills, ButtonFrame, menu::PointerPhase};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn button_appearance_renders_each_fill_and_frame_in_play() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let document = AssetId::parse("ui/title-screen")?;
    let name = "test-menu".to_owned();
    let edit = |operation| EditCommand::EditRuntimeUi {
        document: document.clone(),
        operation,
    };
    session.execute(edit(RuntimeUiEdit::CreateButtonAppearance {
        name: name.clone(),
        widget: 5,
    }))?;
    let fills = ButtonFills {
        normal: [0.0, 0.0, 1.0],
        hover: [0.0, 1.0, 0.0],
        focus: [1.0, 1.0, 0.0],
        pressed: [1.0, 0.0, 0.0],
        disabled: [1.0, 0.0, 1.0],
        frame: ButtonFrame {
            width: 3.0,
            color: [0.0, 1.0, 1.0],
        },
    };
    session.execute(edit(RuntimeUiEdit::SetButtonFills {
        name: name.clone(),
        fills: Box::new(fills),
    }))?;
    let mut disabled = session
        .project()
        .runtime_ui(&document)
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.id == 6)
        .unwrap()
        .clone();
    disabled.disabled = true;
    disabled.button_appearance = Some(name.into_boxed_str());
    session.execute(edit(RuntimeUiEdit::SetWidget { node: disabled }))?;

    let project = session.project();
    let index = project.scene_index(Some("title-screen"))?;
    let mut preview = ScenePreview::new(OffscreenTarget::new(SIZE)?);
    println!("Preview adapter {}", preview.target.gpu.adapter_name());
    let mut play = SceneRenderer::new(project, index)?;
    let menu = play.menu_mut().unwrap();
    menu.layout([SIZE.width as f32, SIZE.height as f32], [0.0; 4])?;
    assert_eq!(menu.ui().layer(), Layer::Pause);
    let bounds = |id| {
        menu.ui()
            .items()
            .iter()
            .find(|item| item.id == id)
            .unwrap()
            .rect
    };
    let settings = bounds(5);
    let quit = bounds(6);
    let sample_at =
        |rect: zeph_ui::Rect| [rect.max[0] - 14.0, f32::midpoint(rect.min[1], rect.max[1])];
    let point = sample_at(settings);
    let pixel = |image: &egui::ColorImage, [x, y]: [f32; 2]| {
        image.pixels[y as usize * image.size[0] + x as usize].to_array()
    };
    let mut frame = |play: &mut SceneRenderer| preview.render_play(project, index, play, 0);
    let normal = frame(&mut play)?;
    assert_eq!(pixel(&normal, point), [0, 0, 255, 255]);
    assert_eq!(pixel(&normal, sample_at(quit)), [255, 0, 255, 255]);
    assert_eq!(
        pixel(&normal, [point[0], settings.min[1] + 1.0]),
        [0, 255, 255, 255]
    );
    let input = |play: &mut SceneRenderer, phase, position| {
        play.menu_mut().unwrap().command(Command::Pointer {
            id: 0,
            phase,
            position,
        })
    };
    input(&mut play, PointerPhase::Move, point)?;
    assert_eq!(pixel(&frame(&mut play)?, point), [0, 255, 0, 255]);
    input(&mut play, PointerPhase::Down, point)?;
    assert_eq!(pixel(&frame(&mut play)?, point), [255, 0, 0, 255]);
    let outside = [settings.max[0] + 5.0, point[1]];
    input(&mut play, PointerPhase::Move, outside)?;
    assert_eq!(pixel(&frame(&mut play)?, point), [255, 255, 0, 255]);
    input(&mut play, PointerPhase::Move, point)?;
    assert_eq!(pixel(&frame(&mut play)?, point), [255, 0, 0, 255]);
    input(&mut play, PointerPhase::Up, outside)?;
    assert_eq!(pixel(&frame(&mut play)?, point), [255, 255, 0, 255]);
    assert_eq!(play.menu().unwrap().ui().layer(), Layer::Pause);
    input(&mut play, PointerPhase::Down, point)?;
    input(&mut play, PointerPhase::Up, point)?;
    assert_eq!(play.menu().unwrap().ui().layer(), Layer::Settings);
    Ok(())
}
