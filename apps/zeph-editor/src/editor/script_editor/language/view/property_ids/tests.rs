use super::argument;

#[test]
fn animation_property_arguments_resolve_real_reference_calls_and_members() {
    let component = zeph_render::ANIMATION_COMPONENT_ID;
    for (source, marker, assigned, write, is_luau) in [
        (
            format!("entities.target:component(\"{component}\").state"),
            "state",
            Some("target"),
            false,
            true,
        ),
        (
            format!("entities[\"target\"]:component('{component}')['move-speed'] = 1"),
            "move-speed",
            Some("target"),
            true,
            true,
        ),
        (
            format!(
                "local animator = entities.target:component(\"{component}\")\nanimator.armed = true"
            ),
            "armed",
            Some("target"),
            true,
            true,
        ),
        (
            format!(
                "local animator = assert(entities.target:component(\"{component}\"))\nreturn animator.state"
            ),
            "state",
            Some("target"),
            false,
            true,
        ),
        (
            format!("entities::get(\"guard\")?.field(\"{component}\", \"armed\")?"),
            "armed",
            Some("guard"),
            false,
            false,
        ),
    ] {
        let at = source.rfind(marker).unwrap() + marker.len();
        let arg = argument(&source, at, is_luau).unwrap_or_else(|| panic!("{source}"));
        assert_eq!(arg.component, Some(component));
        assert_eq!(arg.assigned_field, assigned);
        assert_eq!(&source[arg.range], marker);
        assert_eq!(arg.write, write);
        assert!(arg.referenced);
    }

    for (source, is_luau) in [
        ("return target:component(\"zeph/anim", true),
        ("return target.field(\"zeph/anim", false),
    ] {
        let arg = argument(source, source.len(), is_luau).unwrap();
        assert_eq!(arg.component, None);
        assert!(arg.referenced);
    }
    for source in [
        format!("-- target:component(\"{component}\").armed"),
        format!("local animator = target:component(\"{component}\")\nprint('animator.armed')"),
        format!(
            "local animator = target:component(\"{component}\")\nanimator = {}\nanimator.armed",
            "{}"
        ),
    ] {
        let at = source.rfind("armed").unwrap() + 2;
        assert!(argument(&source, at, true).is_none(), "{source}");
    }
}

#[test]
fn property_id_arguments_follow_real_calls_and_keep_the_rest_of_the_literal() {
    let input = "local π = property(\n 'zeph/outline', \"width\")";
    let at = input.find("width").unwrap() + 2;
    let arg = argument(input, at, true).unwrap();
    assert_eq!(arg.component, Some("zeph/outline"));
    assert_eq!(&input[arg.range], "width");
    for (input, luau) in [
        ("property(\"", true),
        ("entity_properties::get(\"", false),
        ("entity_properties::set( \"zeph/outline\", \"", false),
    ] {
        assert!(argument(input, input.len(), luau).is_some());
    }
    for (input, luau) in [
        ("-- property(\"zeph", true),
        ("obj.property(\"zeph", true),
        ("myproperty(\"zeph", true),
        ("/* entity_properties::get(\"zeph", false),
        ("get(\"zeph", false),
        ("property(other, \"zeph", true),
        ("let sample = r#\"entity_properties::get(\\\"zeph", false),
    ] {
        assert!(argument(input, input.len(), luau).is_none(), "{input}");
    }
}

#[test]
fn declared_members_resolve_to_the_attached_script_in_both_languages() {
    let group = Some(zeph_render::script_properties::RUNTIME_COMPONENT_ID);
    for (input, field, write, text, luau) in [
        ("return script.speed", "speed", false, None, true),
        ("script . speed = 5", "speed", true, None, true),
        ("if script.speed == target then", "speed", false, None, true),
        ("script['end'] = 1", "end", true, None, true),
        ("props::get(\"speed\")", "speed", false, Some(false), false),
        (
            "props::set(\"speed\", v)",
            "speed",
            true,
            Some(false),
            false,
        ),
        (
            "props::get_text(\"label\", buffer)",
            "label",
            false,
            Some(true),
            false,
        ),
        (
            "props::set_text(\"label\", value)",
            "label",
            true,
            Some(true),
            false,
        ),
    ] {
        let at = input.find(field).unwrap() + 1;
        let arg = argument(input, at, luau).unwrap();
        assert_eq!(
            (arg.component, arg.write, arg.text_fields),
            (group, write, text)
        );
        assert_eq!(&input[arg.range], field);
    }
    assert_eq!(argument("script.", 7, true).unwrap().range, 7..7);
    for (input, luau) in [
        ("-- script.speed", true),
        ("print('script.speed')", true),
        ("x.script.speed", true),
        ("myscript.speed", true),
        ("r#\"props::get(\\\"speed", false),
        ("myprops::get(\"speed", false),
        ("props::get(other, \"speed", false),
    ] {
        assert!(
            argument(input, input.find("speed").unwrap() + 1, luau).is_none(),
            "{input}"
        );
    }
}

#[test]
fn luau_script_members_distinguish_concatenation_from_qualified_receivers() {
    let group = Some(zeph_render::script_properties::RUNTIME_COMPONENT_ID);
    for (input, field) in [
        ("return 'Speed: ' .. script.caption", "caption"),
        (
            "return 'Speed: ' .. --[[ note ]] script[\"caption\"]",
            "caption",
        ),
        ("return script['caption' --[[ note ]] ]", "caption"),
    ] {
        let arg = argument(input, input.rfind(field).unwrap() + 2, true).unwrap();
        assert_eq!(arg.component, group, "{input}");
        assert_eq!(&input[arg.range], field, "{input}");
        assert!(!arg.write, "{input}");
    }

    for input in [
        "return obj. -- note\n script.speed",
        "return obj. --[=[ note ]=] script['speed']",
        "return obj: -- note\n script.speed",
        "return obj: --[[ note ]] property('speed')",
        "return another.speed",
        "return script['speed' .. suffix]",
        "-- script.speed",
        "--[=[ script['speed'] ]=]",
        "print(`script.speed`)",
        "return [[script.speed]]",
    ] {
        let at = input.rfind("speed").unwrap() + 2;
        assert!(argument(input, at, true).is_none(), "{input}");
    }
    assert!(argument("-- script.", "-- script.".len(), true).is_none());
}

#[test]
fn luau_script_member_shadowing_falls_back_to_language_help() {
    for input in [
        "local script = data; return script.speed",
        "local script: Settings = data; return script['speed']",
        "local a: {number}, script = data; return script.speed",
        "local function script() return 0 end; return script.speed",
        "local function run(tick, script: Settings) return script.speed end",
        "local run = function(script) return script.speed end",
        "for index, script in items do print(script.speed) end",
        "for script = 0, 5 do print(script.speed) end",
        "local --[[ note ]] script = data; return script['speed']",
    ] {
        let at = input.rfind("speed").unwrap() + 2;
        assert!(argument(input, at, true).is_none(), "{input}");
    }
    for input in [
        "local copy = script; return script.speed",
        "local text = 'local script = data'; return script['speed']",
        "-- local script = data\nreturn script.speed",
        "local function run(tick, actors, speed) return script.speed end",
        "for index, actor in actors do print(script.speed) end",
    ] {
        let at = input.rfind("speed").unwrap() + 2;
        assert!(argument(input, at, true).is_some(), "{input}");
    }
}

#[test]
fn luau_script_member_write_detection_distinguishes_assignments_from_reads() {
    for op in ["=", "+=", "-=", "*=", "/=", "//=", "%=", "^=", "..="] {
        for field in ["script.target", "script['target']"] {
            let input = format!("{field} --[[ keep ]] {op} value");
            let at = input.find("target").unwrap() + 2;
            assert!(argument(&input, at, true).unwrap().write, "{input}");
        }
    }
    for input in [
        "script.target, other = value, 0",
        "script['target'], other.fields[index[2]], rest = value, 0, 1",
        "other, script.target = 0, value",
        "script['target' --[[ note ]] ], other = value, 0",
    ] {
        let at = input.find("target").unwrap() + 2;
        assert!(argument(input, at, true).unwrap().write, "{input}");
    }
    for input in [
        "return script.target == value",
        "return script.target ~= value",
        "return script['target'] <= value",
        "return script.target >= value",
        "return script['target'] .. suffix",
        "return script.target, other",
        "other = script.target",
        "draw(script.target, other)",
        "local items = {script.target, other = value}",
        "script.target.field = value",
    ] {
        let at = input.find("target").unwrap() + 2;
        assert!(!argument(input, at, true).unwrap().write, "{input}");
    }
}
