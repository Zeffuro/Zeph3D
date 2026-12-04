use super::*;
use egui::epaint::text::ByteRangeExt;

#[test]
fn script_snippet_preview_highlights_both_languages_without_wrapping() {
    let ctx = egui::Context::default();
    let _ = ctx.run_ui(Default::default(), |ui| {
        for (rust, source, keyword, ty, comment) in [
            (
                true,
                "let value: u32 = (42); // sample\n",
                "let",
                "u32",
                "//",
            ),
            (
                false,
                "local value: number = (42) -- sample\n",
                "local",
                "number",
                "--",
            ),
        ] {
            let job = snippet_layout(ui, source, rust, true);
            assert_eq!(job.text, source);
            assert_eq!(job.wrap.max_width, f32::INFINITY);
            assert!(!job.wrap.break_anywhere);
            let format_at = |text| {
                let at = source.find(text).unwrap();
                &job.sections
                    .iter()
                    .find(|section| section.byte_range.as_usize().contains(&at))
                    .unwrap()
                    .format
            };
            for (text, kind) in [
                (keyword, TokenKind::Keyword),
                (ty, TokenKind::Type),
                ("42", TokenKind::Literal),
                (comment, TokenKind::Comment),
            ] {
                let format = format_at(text);
                assert_eq!(format.color, token_color(ui, kind));
                assert_eq!(format.font_id, TextStyle::Monospace.resolve(ui.style()));
                assert_eq!(format.underline, egui::Stroke::NONE);
            }
            assert_ne!(format_at("(").color, ui.visuals().text_color());
        }
    });
}

#[test]
fn script_property_header_highlighting_marks_only_directives_before_code() {
    let ctx = egui::Context::default();
    let _ = ctx.run_ui(Default::default(), |ui| {
        for (marker, code) in [("--@property", "return 0"), ("//@property", "#![no_std]")] {
            let source = format!(
                "{marker} {{\"name\":\"café\",\"default\":[1,2,3]}}\n{code}\n{marker} {{\"ignored\":true}}\n"
            );
            let job = if marker.starts_with('/') {
                layout_tokens(ui, &source, &[], &[], rust_lexical::tokens(&source), true, 0)
            } else {
                layout_source(ui, &source, &[], &[], true)
            };
            let color_at = |offset| {
                job.sections.iter()
                    .find(|section| section.byte_range.as_usize().contains(&offset))
                    .unwrap().format.color
            };
            assert_eq!(job.text, source);
            assert_eq!(color_at(0), token_color(ui, TokenKind::Keyword));
            assert_eq!(color_at(source.find("name").unwrap()), token_color(ui, TokenKind::Name));
            assert_eq!(color_at(source.find("café").unwrap()), token_color(ui, TokenKind::Literal));
            assert_eq!(color_at(source.rfind(marker).unwrap()), token_color(ui, TokenKind::Comment));
        }
    });
}

#[test]
fn luau_lexical_highlighting_handles_live_source() {
    let text = concat!(
        "--[=[comment\nend ]==] still comment]=]\r\n",
        "local value: number = .5e-2 + 0xff + 0b0101_1010\n",
        r#"local message = `π \u{61} {if true then {"escaped \""} else `x {nil}`}!`"#,
        "\n",
        "-- ordinary comment\r\n",
        "return [==[café\n\n]=] goes here]==], 'unfinished\n",
        "end",
    );
    let actual: Vec<_> = lexical::tokens(text)
        .map(|token| (&text[token.bytes], token.kind))
        .collect();
    use TokenKind::{Comment, Keyword, Literal, Type};
    assert_eq!(
        actual,
        [
            ("--[=[comment\nend ]==] still comment]=]", Comment),
            ("local", Keyword),
            ("number", Type),
            (".5e-2", Literal),
            ("0xff", Literal),
            ("0b0101_1010", Literal),
            ("local", Keyword),
            ("`π \\u{61} {", Literal),
            ("if", Keyword),
            ("true", Literal),
            ("then", Keyword),
            ("\"escaped \\\"\"", Literal),
            ("else", Keyword),
            ("`x {", Literal),
            ("nil", Literal),
            ("}`", Literal),
            ("}!`", Literal),
            ("-- ordinary comment", Comment),
            ("return", Keyword),
            ("[==[café\n\n]=] goes here]==]", Literal),
            ("'unfinished", Literal),
            ("end", Keyword),
        ]
    );
}

#[test]
fn luau_lexical_colors_preserve_semantic_spans_and_underlines() {
    let ctx = egui::Context::default();
    let mut checked = false;
    let _ = ctx.run_ui(Default::default(), |ui| {
        let text = "local actor: ZephActor = nil";
        let actor = text.find("actor").unwrap();
        let zeph = text.find("ZephActor").unwrap();
        let tokens = [
            Token {
                bytes: actor..actor + "actor".len(),
                kind: TokenKind::Name,
            },
            Token {
                bytes: zeph..zeph + 4,
                kind: TokenKind::Name,
            },
        ];
        let marks = [Mark {
            bytes: actor + 2..actor + 10,
            severity: Severity::Error,
        }];
        let job = layout_source(ui, text, &tokens, &marks, true);
        assert_eq!(job.text, text);
        let format = |at| {
            &job.sections
                .iter()
                .find(|section| section.byte_range.as_usize().contains(&at))
                .unwrap()
                .format
        };
        assert_eq!(format(0).color, token_color(ui, TokenKind::Keyword));
        assert_eq!(format(actor).color, token_color(ui, TokenKind::Name));
        assert_eq!(format(zeph).color, token_color(ui, TokenKind::Name));
        assert_eq!(format(zeph + 4).color, token_color(ui, TokenKind::Type));
        assert_eq!(
            format(text.len() - 3).color,
            token_color(ui, TokenKind::Literal)
        );
        assert_eq!(format(actor + 1).underline, egui::Stroke::NONE);
        for at in actor + 2..actor + 10 {
            assert_eq!(
                format(at).underline.color,
                diagnostic_color(ui, Severity::Error)
            );
        }
        checked = true;
    });
    assert!(checked);
}

#[test]
fn docked_luau_source_fills_panel_and_keeps_gutter_aligned_when_scrolling() {
    let ctx = egui::Context::default();
    let mut language = Language::default();
    let mut open = ScriptDocument {
        id: zeph_asset::AssetId::parse("script/layout-test").unwrap(),
        module: None,
        path: "layout-test.luau".into(),
        text: "local a = 'π'\r\n\r\nreturn a\r\n".into(),
        saved: String::new(),
        save_error: None,
        revision: 0,
        #[cfg(feature = "luau")]
        syntax_error: None,
        #[cfg(feature = "luau")]
        syntax_edited_at: None,
    };
    let mut frame = |open: &mut ScriptDocument, events| {
        let mut size = egui::Vec2::ZERO;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 360.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                ui.label("Scripts");
                size = language.edit(ui, open, 0).response.rect.size();
            },
        );
        (output, size)
    };
    let (short, size) = frame(&mut open, vec![]);
    assert!(size.y > 300.0, "{size:?}");
    let (_, short_source) = text_shape(&short, &open.text);
    assert_eq!(short_source.galley.rows.len(), 4);
    assert!(short_source.galley.job.sections.iter().any(|section| {
        section.byte_range.slice(short_source.galley.text()) == "local"
            && section.format.color != short_source.galley.job.sections[1].format.color
    }));
    for (index, row) in short_source.galley.rows.iter().enumerate() {
        let (_, number) = text_shape(&short, &(index + 1).to_string());
        assert!(
            (number.pos.y + number.galley.rect.center().y
                - short_source.pos.y
                - row.rect().center().y)
                .abs()
                <= 1.0
        );
    }

    open.text = format!(
        "local long = '{}'\n{}",
        "x".repeat(150),
        "return 1\n".repeat(60)
    );
    let (top, _) = frame(&mut open, vec![]);
    let (_, top_number) = text_shape(&top, "1");
    let (clip, top_source) = text_shape(&top, &open.text);
    assert_eq!(top_source.galley.rows.len(), 62);
    assert!(top_source.galley.rect.width() > clip.width());
    let (x, y) = (top_source.pos.x, top_source.pos.y);
    let wheel = |delta| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    };
    frame(
        &mut open,
        vec![
            egui::Event::PointerMoved(clip.center()),
            wheel(egui::vec2(-120.0, -180.0)),
        ],
    );
    let (scrolled, _) = frame(&mut open, vec![]);
    let (_, source) = text_shape(&scrolled, &open.text);
    assert!(source.pos.x < x && source.pos.y < y);
    let (line, number) = scrolled
        .shapes
        .iter()
        .find_map(|clipped| {
            let egui::Shape::Text(shape) = &clipped.shape else {
                return None;
            };
            Some((shape.galley.text().parse::<usize>().ok()?, shape))
        })
        .unwrap();
    assert!(line > 1);
    assert!(
        (number.pos.x + number.galley.rect.right()
            - top_number.pos.x
            - top_number.galley.rect.right())
        .abs()
            <= 1.0
    );
    assert!(
        (number.pos.y + number.galley.rect.center().y
            - source.pos.y
            - source.galley.rows[line - 1].rect().center().y)
            .abs()
            <= 1.0
    );
}

#[test]
fn docked_luau_minimap_click_and_drag_scroll_the_source_and_viewport_indicator() {
    let ctx = egui::Context::default();
    let mut language = Language::default();
    let mut open = navigation_document(4, "local value = 1234567890\n".repeat(2400));
    let source_id = source_id(&open, open.revision);
    let map_id = source_id.with("minimap");
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    ctx.memory_mut(|memory| memory.request_focus(source_id));
    let top = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let map = ctx.read_response(map_id).unwrap().rect;
    let initial_thumb = minimap_thumb(&top, map);
    let (_, top_source) = text_shape(&top, &open.text);
    let original_caret = focused_caret(&ctx, source_id);
    let mini_mesh = top
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Mesh(mesh) if clipped.clip_rect == map => Some(mesh),
            _ => None,
        })
        .expect("minimap code preview");
    assert!(!mini_mesh.vertices.is_empty());
    assert!(mini_mesh.vertices.len() <= map.height() as usize * 12 * 4);

    let target = egui::pos2(map.center().x, map.top() + map.height() * 0.76);
    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![egui::Event::PointerMoved(target)],
    );
    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![pointer_button(target, true), pointer_button(target, false)],
    );
    let clicked = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let clicked_thumb = minimap_thumb(&clicked, map);
    let (_, clicked_source) = text_shape(&clicked, &open.text);
    assert!(clicked_thumb.top() > initial_thumb.top() + map.height() * 0.5);
    assert!(clicked_source.pos.y < top_source.pos.y - 1000.0);
    assert_eq!(clicked_source.pos.x, top_source.pos.x);
    assert_eq!(focused_caret(&ctx, source_id), original_caret);

    let start = clicked_thumb.center();
    let finish = egui::pos2(start.x, map.top() + map.height() * 0.26);
    for events in [
        vec![egui::Event::PointerMoved(start)],
        vec![pointer_button(start, true)],
        vec![egui::Event::PointerMoved(start - egui::vec2(0.0, 10.0))],
        vec![
            egui::Event::PointerMoved(finish),
            pointer_button(finish, false),
        ],
    ] {
        navigation_frame(&ctx, &mut language, &mut open, events);
    }
    let dragged = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let dragged_thumb = minimap_thumb(&dragged, map);
    let (_, dragged_source) = text_shape(&dragged, &open.text);
    assert!(dragged_thumb.center().distance(finish) < 2.0);
    assert!(dragged_source.pos.y > clicked_source.pos.y + 1000.0);
    assert!(dragged_source.pos.y < top_source.pos.y - 1000.0);
    assert_eq!(dragged_source.pos.x, top_source.pos.x);
    assert_eq!(focused_caret(&ctx, source_id), original_caret);
    assert_eq!(open.text, open.saved);
}

fn minimap_thumb(output: &egui::FullOutput, map: egui::Rect) -> egui::Rect {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(shape)
                if clipped.clip_rect == map
                    && shape.rect.width() < map.width()
                    && shape.rect.width() > map.width() * 0.5 =>
            {
                Some(shape.rect)
            }
            _ => None,
        })
        .expect("minimap visible region indicator")
}

#[test]
fn docked_luau_go_to_line_reveals_a_unicode_crlf_source_position() {
    let ctx = egui::Context::default();
    let mut language = Language::default();
    let line = "local π = '😀'\r\n";
    let mut open = navigation_document(1, line.repeat(70));
    let id = source_id(&open, open.revision);
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let shortcut = key(Key::G, Modifiers::CTRL);
    navigation_frame(&ctx, &mut language, &mut open, vec![shortcut.clone()]);
    assert!(!ctx.memory(|memory| memory.has_focus(id.with("go-to-line"))));

    ctx.memory_mut(|memory| memory.request_focus(id));
    navigation_frame(&ctx, &mut language, &mut open, vec![shortcut]);
    assert!(ctx.memory(|memory| memory.has_focus(id.with("go-to-line"))));
    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![
            egui::Event::Text("71".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    let jumped = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let expected = open.text.chars().count();
    assert_eq!(focused_caret(&ctx, id), expected);
    assert_visible_caret(&jumped, &open.text, expected);

    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![key(Key::G, Modifiers::CTRL)],
    );
    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![key(Key::Escape, Modifiers::NONE)],
    );
    assert_eq!(focused_caret(&ctx, id), expected);

    let mut other = navigation_document(2, "return 42\n".into());
    language.invalidate(true);
    navigation_frame(&ctx, &mut language, &mut other, vec![]);
    language.invalidate(true);
    ctx.memory_mut(|memory| memory.request_focus(id));
    let restored = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    assert_eq!(focused_caret(&ctx, id), expected);
    assert_visible_caret(&restored, &open.text, expected);
}

#[test]
fn docked_luau_problems_click_reveals_the_reported_column() {
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let mut language = Language::default();
    let line = "local π = '😀'\r\n";
    let prefix = "local π = '😀";
    let mut open = navigation_document(1, line.repeat(65));
    let before = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let (source_clip, source_shape) = text_shape(&before, &open.text);
    let diagnostic_line = 58;
    let column = prefix.encode_utf16().count();
    language.diagnostics = Some(super::super::diagnostics::Diagnostics::parse(
        0,
        &open.text,
        serde_json::json!({
            "items": [{
                "range": {
                    "start": {"line": diagnostic_line, "character": column},
                    "end": {"line": diagnostic_line, "character": column + 1}
                },
                "severity": 1,
                "message": "Test problem"
            }]
        }),
    ));
    let initial = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let (clip, text) = text_shape(&initial, &open.text);
    assert_eq!(clip, source_clip);
    assert_eq!(text.pos, source_shape.pos);
    let (_, header) = text_shape(&initial, "Problems (1 errors, 0 warnings, 0 notes)");
    assert!(header.pos.y >= source_clip.bottom());
    click(
        &ctx,
        &mut language,
        &mut open,
        header.pos + header.galley.rect.center().to_vec2(),
    );
    let expanded = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let (clip, text) = text_shape(&expanded, &open.text);
    assert_eq!(clip, source_clip);
    assert_eq!(text.pos, source_shape.pos);
    let (clip, item) = text_shape(&expanded, "Error on line 59: Test problem");
    let item_center = item.pos + item.galley.rect.center().to_vec2();
    assert!(clip.contains(item_center), "{clip:?}, {item_center:?}");
    click(&ctx, &mut language, &mut open, item_center);
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let jumped = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let expected = diagnostic_line * line.chars().count() + prefix.chars().count();
    let id = source_id(&open, open.revision);
    assert_eq!(focused_caret(&ctx, id), expected);
    assert_visible_caret(&jumped, &open.text, expected);

    language.navigation.jump(open.revision, 0);
    let mut other = navigation_document(2, "return 42\n".into());
    language.invalidate(true);
    navigation_frame(&ctx, &mut language, &mut other, vec![]);
    ctx.memory_mut(|memory| memory.request_focus(id));
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    assert_eq!(focused_caret(&ctx, id), expected);
}

#[test]
fn docked_wgsl_problems_use_unsaved_text_and_jump_to_the_authored_span() {
    let ctx = egui::Context::default();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let mut language = Language::default();
    language.set_diagnostic_idle(std::time::Duration::ZERO);
    let good = "// 🧪 sample\n".repeat(55)
        + "fn surface(input: Surface, params: Params) -> vec3f { return vec3f(0.5); }\n";
    let mut open = navigation_document(1, good.clone());
    open.id = zeph_asset::AssetId::parse("shader/navigation").unwrap();
    open.path = "navigation.wgsl".into();
    open.text = good.replace("vec3f(0.5)", "missing_color");
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    language.shader_diagnostics.finish_test_job();

    let initial = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let diagnostic = language
        .shader_diagnostics
        .problem(open.revision, &open.text)
        .unwrap();
    let byte = open.text.find("missing_color").unwrap();
    assert_eq!(diagnostic.location, Some((56, byte)));
    let marks = language.shader_diagnostics.marks(open.revision, &open.text);
    assert_eq!(marks[0].bytes, byte..byte + "missing_color".len());
    let problem = format!("Error on line 56: {}", diagnostic.message);
    let (_, header) = text_shape(&initial, "Problems (1 errors, 0 warnings, 0 notes)");
    click(
        &ctx,
        &mut language,
        &mut open,
        header.pos + header.galley.rect.center().to_vec2(),
    );
    let expanded = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let (_, row) = text_shape(&expanded, &problem);
    click(
        &ctx,
        &mut language,
        &mut open,
        row.pos + row.galley.rect.center().to_vec2(),
    );
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let jumped = navigation_frame(&ctx, &mut language, &mut open, vec![]);
    let id = source_id(&open, open.revision);
    let expected = open.text[..byte].chars().count();
    assert_eq!(focused_caret(&ctx, id), expected);
    assert_visible_caret(&jumped, &open.text, expected);
    assert_eq!(open.saved, good);
    assert!(open.save_error.is_none());

    open.text = good.replace("0.5", "0.7");
    assert!(
        language
            .shader_diagnostics
            .marks(open.revision, &open.text)
            .is_empty()
    );
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    language.shader_diagnostics.finish_test_job();
    assert!(
        language
            .shader_diagnostics
            .problem(open.revision, &open.text)
            .is_none()
    );
    assert_eq!(open.saved, good);
    assert!(open.is_dirty());
}

fn navigation_document(revision: u64, text: String) -> ScriptDocument {
    ScriptDocument {
        id: zeph_asset::AssetId::parse(format!("script/navigation-{revision}")).unwrap(),
        module: None,
        path: format!("navigation-{revision}.luau").into(),
        saved: text.clone(),
        save_error: None,
        text,
        revision,
        #[cfg(feature = "luau")]
        syntax_error: None,
        #[cfg(feature = "luau")]
        syntax_edited_at: None,
    }
}

#[test]
fn property_id_completion_and_hover_use_the_active_script_declarations_without_a_server() {
    let source = r#"--@property {"name":"warmth","label":"Warmth","type":"number_slider","min":0,"max":3,"default":1,"description":"Controls the glow of this lamp."}
local warmth = property("zeph/script-properties", "warmth")
local outline = property("zeph/outline", "width")
"#;
    let mut language = Language::default();
    let mut open = navigation_document(0, source.into());
    let at = open.text.rfind("warmth").unwrap() + 2;
    language.caret = Some(at);
    assert!(language.complete_property_id(&open, at));
    let options = &language.completion_reply(&open.text).unwrap().completions;
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].label, "warmth");
    assert_eq!(&open.text[options[0].range.clone()], "warmth");
    let help = language.property_at(&open, at).unwrap();
    assert!(help.contains("Controls the glow of this lamp.") && help.contains("Range"));
    let at = open.text.find("width").unwrap();
    assert!(
        language
            .property_at(&open, at)
            .unwrap()
            .contains("source texels")
    );
    open.text = open.text.replace("warmth", "intensity");
    language.invalidate(false);
    assert!(
        language
            .property_at(&open, open.text.rfind("intensity").unwrap())
            .is_some()
    );
}

#[test]
fn entity_reference_completion_only_offers_declared_entity_fields() {
    let source = "--- The moving panel.\n--@property {\"name\":\"door\",\"type\":\"entity\",\"default\":null}\n--@property {\"name\":\"delay\",\"default\":1}\nlocal target = entities.d";
    let mut language = Language::default();
    let open = navigation_document(0, source.into());
    language.caret = Some(source.len());
    assert!(language.complete_property_id(&open, source.len()));
    let rows = &language.completion_reply(source).unwrap().completions;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "door");
    assert!(
        rows[0]
            .detail
            .as_ref()
            .unwrap()
            .contains("The moving panel.")
    );
}

#[test]
fn animation_property_completion_uses_the_assigned_graph_and_respects_read_only_state()
-> anyhow::Result<()> {
    use serde_json::json;
    use zeph_render::{ANIMATION_COMPONENT_ID, editing::EditSession};

    let animator = |id, inputs| {
        json!({
            "id": id, "name": id,
            "visual":{"type":"sprite", "texture":"texture/checker", "size":[1,1]},
            "components":[
                {"type": "zeph/sprite-animation", "version":1, "fields":{
                    "initial":"Idle", "clips":[{"name":"Idle", "fps":12, "frames":[[0,0,1,1]]}]
                }},
                {"type":ANIMATION_COMPONENT_ID, "version":1, "fields":{
                    "initial":"Idle", "states":[{"name":"Idle","clip":"Idle","looping":true}],
                    "inputs": inputs,
                }},
            ]
        })
    };
    let manifest = json!({
        "version":1,"title":"Animation properties","default_scene":"main",
        "prefabs":{
            "pickup":{
                "version":1,
                "entities":[
                    animator("pickup", json!({"ready": true})),
                    {"id":"prefab-script","name":"Prefab script","components":[
                        {"type":"zeph/luau-script","version":1,"fields":{
                            "source":"script/navigation-0",
                            "script_property/script/navigation-0/pickup":{"type":"entity","value":"pickup"},
                            "script_property/script/navigation-0/door":{"type":"entity","value":"pickup"},
                        }}
                    ]}
                ]
            }
        },
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                animator("door", json!({"close-rate": 0.5})),
                animator("guard", json!({"armed": false})),
                {"id":"logic","name":"Logic","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{
                        "source":"script/navigation-0",
                        "script_property/script/navigation-0/door":{"type":"entity","value":"door"},
                        "script_property/script/navigation-0/guard":{"type":"entity","value":"guard"},
                    }}
                ]}
            ]}}]
    });
    let session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let mut language = Language::default();
    let root = format!("local animator = entities.door:component(\"{ANIMATION_COMPONENT_ID}\")\n");
    let source = format!("{root}animator. = true");
    let mut open = navigation_document(0, source.clone());
    language.set_animation_scope(&session, "main", &open.id);
    let at = source.rfind("animator.").unwrap() + "animator.".len();
    language.caret = Some(at);
    assert!(language.complete_property_id(&open, at));
    let options = &language.completion_reply(&open.text).unwrap().completions;
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].label, "close-rate");
    assert_eq!(options[0].text, "[\"close-rate\"]");
    assert!(options[0].detail.as_ref().unwrap().contains("number"));
    open.text = format!("{root}return animator.state");
    let at = open.text.len();
    assert!(
        language
            .property_at(&open, at)
            .unwrap()
            .contains("Script read only")
    );
    open.text = format!("{root}return animator['close-rate']");
    let at = open.text.rfind("close-rate").unwrap() + 2;
    assert!(
        language
            .property_at(&open, at)
            .unwrap()
            .contains("Default 0.5")
    );
    assert!(language.property_at(&open, open.text.len()).is_none());
    open.text = format!(
        "local animator = entities.pickup:component(\"{ANIMATION_COMPONENT_ID}\")\nreturn animator.ready"
    );
    let at = open.text.len();
    assert!(
        language
            .property_at(&open, at)
            .unwrap()
            .contains("Default true")
    );
    Ok(())
}

#[test]
fn script_member_completion_uses_docs_and_inserts_valid_keyword_access() {
    let source = "--- Time between pulses.\n--@property {\"name\":\"end\",\"default\":1}\nreturn function() return script.en end";
    let mut language = Language::default();
    let open = navigation_document(0, source.into());
    let at = source.find("script.en").unwrap() + "script.en".len();
    language.caret = Some(at);
    assert!(language.complete_property_id(&open, at));
    let options = &language.completion_reply(&open.text).unwrap().completions;
    assert_eq!(options.len(), 1);
    assert_eq!(&source[options[0].range.clone()], ".en");
    assert_eq!(options[0].text, "[\"end\"]");
    assert!(
        options[0]
            .detail
            .as_ref()
            .unwrap()
            .contains("Time between pulses.")
    );
}

#[test]
fn rainbow_brackets_match_by_depth_and_ignore_literals() {
    let ctx = egui::Context::default();
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        let text = "f({ name = '(' }) -- [ ]";
        let color = |job: &egui::text::LayoutJob, offset: usize| {
            job.sections
                .iter()
                .find(|section| section.byte_range.contains(&egui::text::ByteIndex(offset)))
                .unwrap()
                .format
                .color
        };
        let painted = layout_source(ui, text, &[], &[], true);
        assert_eq!(
            color(&painted, text.find('(').unwrap()),
            color(&painted, text.rfind(')').unwrap())
        );
        assert_eq!(
            color(&painted, text.find('{').unwrap()),
            color(&painted, text.find('}').unwrap())
        );
        assert_ne!(
            color(&painted, text.find('(').unwrap()),
            color(&painted, text.find('{').unwrap())
        );
        assert_eq!(
            color(&painted, text.find("'('").unwrap() + 1),
            token_color(ui, TokenKind::Literal)
        );
        assert_eq!(
            color(&painted, text.rfind('[').unwrap()),
            token_color(ui, TokenKind::Comment)
        );
        let disabled = layout_source(ui, text, &[], &[], false);
        assert_eq!(
            color(&disabled, text.find('(').unwrap()),
            ui.visuals().text_color()
        );

        let text = r##"f('(', br#"[ { "  ]"#)"##;
        let painted = layout_tokens(ui, text, &[], &[], rust_lexical::tokens(text), true, 0);
        assert_eq!(
            color(&painted, text.find("'('").unwrap() + 1),
            token_color(ui, TokenKind::Literal)
        );
        assert_eq!(
            color(&painted, text.find('[').unwrap()),
            token_color(ui, TokenKind::Literal)
        );
    });
}

#[cfg(feature = "luau")]
#[test]
fn script_insert_undo_preserves_existing_source_and_redoes_one_edit() {
    let ctx = egui::Context::default();
    let mut language = Language::default();
    let original = "--!strict\n-- original edit\nreturn {}\n";
    let mut open = navigation_document(1, original.into());
    let insertion = "--@property {\"name\":\"size\",\"default\":1}\n";
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    language.insert_source(&ctx, &mut open, "--!strict\n".len(), insertion);
    let inserted = open.text.clone();
    assert!(inserted.contains(insertion));
    navigation_frame(&ctx, &mut language, &mut open, vec![]);
    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![key(Key::Z, Modifiers::COMMAND)],
    );
    assert_eq!(open.text, original);
    navigation_frame(
        &ctx,
        &mut language,
        &mut open,
        vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)],
    );
    assert_eq!(open.text, inserted);
}

fn navigation_frame(
    ctx: &egui::Context,
    language: &mut Language,
    open: &mut ScriptDocument,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let revision = open.revision;
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(440.0, 330.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            ui.horizontal_wrapped(|ui| language.go_to_line(ui, open, revision));
            language.edit_docked(ui, open, None);
        },
    )
}

fn key(key: Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn click(ctx: &egui::Context, language: &mut Language, open: &mut ScriptDocument, pos: egui::Pos2) {
    navigation_frame(ctx, language, open, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        navigation_frame(
            ctx,
            language,
            open,
            vec![egui::Event::PointerMoved(pos), pointer_button(pos, pressed)],
        );
    }
}

fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn focused_caret(ctx: &egui::Context, id: egui::Id) -> usize {
    assert!(ctx.memory(|memory| memory.has_focus(id)));
    let range = TextEdit::load_state(ctx, id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap();
    assert!(range.is_empty());
    range.primary.index.into()
}

fn assert_visible_caret(output: &egui::FullOutput, text: &str, char_offset: usize) {
    let (clip, source) = text_shape(output, text);
    let cursor = source
        .galley
        .pos_from_cursor(egui::text::CCursor::new(char_offset))
        .translate(source.pos.to_vec2());
    assert!(clip.contains(cursor.center()), "{clip:?}, {cursor:?}");
}

fn text_shape<'a>(
    output: &'a egui::FullOutput,
    text: &str,
) -> (egui::Rect, &'a egui::epaint::TextShape) {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => {
                Some((clipped.clip_rect, shape))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing text shape for {text:?}"))
}
