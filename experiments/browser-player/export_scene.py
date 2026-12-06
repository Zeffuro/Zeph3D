import argparse
import json
import math
import re
import struct
import unicodedata
from pathlib import Path


FIXTURE = Path(__file__).resolve().parent / "fixture"
WORLD_LIMIT = 1_000_000.0
BACKGROUND = (0.025, 0.07, 0.10)
SPAWN = "Browser Spawn"
GOAL = "Browser Goal"
CHECKER_SIZE = 8
F32 = struct.Struct("<f")
VERTEX = struct.Struct("<8f")
POSITION = struct.Struct("<3f")

# Zeph3D's built-in cube has corners at ±1 and outward CCW triangles.
CORNERS = (
    (-1, -1, -1), (1, -1, -1), (1, 1, -1), (-1, 1, -1),
    (-1, -1, 1), (1, -1, 1), (1, 1, 1), (-1, 1, 1),
)
FACES = (
    (4, 5, 6, 7), (3, 7, 6, 2), (0, 4, 7, 3),
    (5, 1, 2, 6), (1, 0, 3, 2), (0, 1, 5, 4),
)
FACE_LIGHT = (0.85, 1.0, 0.60, 0.74, 0.72, 0.49)


def _unique_fields(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate field {key!r}")
        result[key] = value
    return result


def _read_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique_fields)
    except ValueError as exc:
        raise ValueError(f"{path.name}: {exc}") from exc


def _fields(value, label, required, optional=()):
    if not isinstance(value, dict):
        raise ValueError(f"{label} must be an object")
    keys = value.keys()
    extra = sorted(keys - set(required) - set(optional))
    missing = sorted(set(required) - keys)
    if extra:
        raise ValueError(f"{label} has unsupported fields: {', '.join(extra)}")
    if missing:
        raise ValueError(f"{label} is missing fields: {', '.join(missing)}")
    return value


def _text(value, label):
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{label} must be nonempty text")
    return value


def _number(value, label, minimum, maximum):
    if type(value) not in (int, float) or not minimum <= value <= maximum:
        raise ValueError(f"{label} must be a number in [{minimum}, {maximum}]")
    return float(value)


def _vector(value, label, length, minimum, maximum):
    if not isinstance(value, (list, tuple)) or len(value) != length:
        raise ValueError(f"{label} must contain {length} numbers")
    return tuple(_number(component, label, minimum, maximum) for component in value)


def _version(value, label):
    if type(value) is not int or value != 1:
        raise ValueError(f"{label} version must be 1")


def _scene(project):
    _fields(project, "project", ("version", "title", "default_scene", "scenes"))
    _version(project["version"], "project")
    _text(project["title"], "project title")
    scenes = project["scenes"]
    if not isinstance(scenes, list) or len(scenes) != 1:
        raise ValueError("project must contain one inline scene")
    scene = _fields(
        scenes[0], "scene", ("id", "title", "background", "geometry"), ("projection", "style")
    )
    scene_id = _text(scene["id"], "scene ID")
    if not re.fullmatch(r"[a-z0-9-]+", scene_id) or project["default_scene"] != scene_id:
        raise ValueError("default_scene must name the authored scene ID")
    _text(scene["title"], "scene title")
    if scene.get("projection", "perspective") != "perspective":
        raise ValueError("scene projection must be perspective")
    if scene.get("style", "standard") != "standard":
        raise ValueError("scene style must be standard")
    if _vector(scene["background"], "scene background", 3, 0, 1) != BACKGROUND:
        raise ValueError(f"scene background must use the browser background {BACKGROUND}")
    geometry = _fields(scene["geometry"], "geometry", ("type", "entities"))
    if geometry["type"] != "entities":
        raise ValueError("scene geometry must be an authored entity scene")
    entities = geometry["entities"]
    if not isinstance(entities, list) or not 3 <= len(entities) <= 10_000:
        raise ValueError("scene must contain 3 to 10000 entities")
    return scene


def _profile(profile):
    _fields(profile, "browser profile", ("version", "bounds", "goal_radius", "checker_rgba", "tints"))
    _version(profile["version"], "browser profile")
    if not isinstance(profile["tints"], dict):
        raise ValueError("browser profile tints must map cube IDs to RGB")
    bounds = _vector(profile["bounds"], "bounds", 4, -WORLD_LIMIT, WORLD_LIMIT)
    radius = _number(profile["goal_radius"], "goal radius", 0.01, WORLD_LIMIT)
    min_x, min_z, max_x, max_z = bounds
    if min_x >= max_x or min_z >= max_z:
        raise ValueError("bounds must have positive width and depth")
    colors = profile["checker_rgba"]
    if not isinstance(colors, list) or len(colors) != 2 or colors[0] == colors[1]:
        raise ValueError("checker_rgba must have two distinct colors")
    for color in colors:
        if (
            not isinstance(color, list)
            or len(color) != 4
            or any(type(channel) is not int or not 0 <= channel <= 255 for channel in color)
            or color[-1] != 255
        ):
            raise ValueError("checker_rgba colors must be opaque RGB with integer channels in [0, 255]")
    return bounds, radius, colors


def _entities(entities, tints):
    ids, cube_ids, markers = set(), set(), {}
    geometry = bytearray()
    for entity in entities:
        _fields(entity, "entity", ("id", "name"), ("parent", "transform", "visual", "components"))
        entity_id = _text(entity["id"], "entity ID")
        label = f"entity {entity_id!r}"
        if not re.fullmatch(r"[a-z0-9_-]{1,64}", entity_id) or entity_id in ids:
            raise ValueError(f"{label} has an invalid or duplicate ID")
        ids.add(entity_id)
        name = _text(entity["name"], f"{label} name")
        if len(name) > 120 or any(unicodedata.category(char) in ("Cc", "Cs") for char in name):
            raise ValueError(f"{label} has an invalid name")
        if entity.get("parent") is not None or entity.get("components", []) != []:
            raise ValueError(f"{label} must be a root entity without components")
        transform = _fields(
            entity.get("transform", {}), f"{label} transform", (),
            ("translation", "rotation_degrees", "scale"),
        )
        position = _vector(
            transform.get("translation", (0, 0, 0)), f"{label} translation",
            3, -WORLD_LIMIT, WORLD_LIMIT,
        )
        _vector(transform.get("rotation_degrees", (0, 0, 0)), f"{label} rotation", 3, 0, 0)
        scale = _vector(transform.get("scale", (1, 1, 1)), f"{label} scale", 3, 0.000001, WORLD_LIMIT)
        if name in (SPAWN, GOAL):
            if name in markers:
                raise ValueError(f"duplicate {name} marker")
            if entity.get("visual") is not None or position[1] != 0 or scale != (1, 1, 1):
                raise ValueError(f"{name} must be an empty unit-scale marker at Y=0")
            markers[name] = (position[0], position[2])
            continue
        if entity.get("visual") != {"type": "cube"}:
            raise ValueError(f"{label} must use a cube visual")
        if entity_id not in tints:
            raise ValueError(f"browser profile has no tint for {label}")
        cube_ids.add(entity_id)
        tint = _vector(tints[entity_id], f"{label} tint", 3, 0, 1)
        _append_cube(geometry, position, scale, tint, label)
    if markers.keys() != {SPAWN, GOAL} or not cube_ids:
        raise ValueError(f"scene needs a cube and exactly one marker each for {SPAWN} and {GOAL}")
    unused = sorted(tints.keys() - cube_ids)
    if unused:
        raise ValueError(f"browser profile tints have unknown cube IDs: {', '.join(unused)}")
    return bytes(geometry), markers[SPAWN], markers[GOAL]


def _append_cube(geometry, position, scale, tint, label):
    corners = [
        POSITION.unpack(POSITION.pack(*(
            offset + size * axis for offset, size, axis in zip(position, scale, corner)
        )))
        for corner in CORNERS
    ]
    if any(low == high for low, high in zip(corners[0], corners[6])):
        raise ValueError(f"{label} collapses at f32 vertex precision")
    for face, light in zip(FACES, FACE_LIGHT):
        a, b, _, d = (corners[index] for index in face)
        u, v = math.dist(a, b) / 1.5, math.dist(a, d) / 1.5
        uvs = ((0, v), (u, v), (u, 0), (0, 0))
        rgb = tuple(channel * light for channel in tint)
        for index in (0, 1, 2, 0, 2, 3):
            geometry.extend(VERTEX.pack(*corners[face[index]], *uvs[index], *rgb))


def _validate_markers(spawn, goal, bounds, radius):
    def f32(value):
        return F32.unpack(F32.pack(value))[0]

    min_x, min_z, max_x, max_z = map(f32, bounds)
    if min_x >= max_x or min_z >= max_z:
        raise ValueError("bounds collapse at f32 gameplay precision")
    spawn, goal = tuple(map(f32, spawn)), tuple(map(f32, goal))
    radius = f32(radius)
    x, z = spawn
    if not (min_x <= x <= max_x and min_z <= z <= max_z):
        raise ValueError(f"{SPAWN} falls outside bounds")
    x, z = goal
    if not (min_x + radius <= x <= max_x - radius and min_z + radius <= z <= max_z - radius):
        raise ValueError(f"{GOAL} circle falls outside bounds")
    if math.dist(spawn, goal) <= radius:
        raise ValueError(f"{SPAWN} overlaps the goal circle")


def export_scene(project_path: Path, profile_path: Path, output_dir: Path) -> None:
    scene = _scene(_read_json(project_path))
    profile = _read_json(profile_path)
    bounds, radius, colors = _profile(profile)
    geometry, spawn, goal = _entities(scene["geometry"]["entities"], profile["tints"])
    _validate_markers(spawn, goal, bounds, radius)
    texture = b"".join(
        bytes(colors[(row // 4 + col // 4) % 2])
        for row in range(CHECKER_SIZE)
        for col in range(CHECKER_SIZE)
    )
    metadata = {
        "version": 1,
        "title": scene["title"],
        "spawn": spawn,
        "bounds": bounds,
        "goal": (*goal, radius),
        "texture_size": (CHECKER_SIZE, CHECKER_SIZE),
    }
    files = {
        "scene.json": (json.dumps(metadata, ensure_ascii=False, sort_keys=True) + "\n").encode("utf-8"),
        "geometry.bin": geometry,
        "texture.rgba": texture,
    }
    output_dir.mkdir(parents=True, exist_ok=True)
    for name, payload in files.items():
        (output_dir / name).write_bytes(payload)


def main():
    parser = argparse.ArgumentParser(description="Export a static Zeph3D scene for the browser player.")
    parser.add_argument("output_dir", type=Path)
    parser.add_argument("--project", type=Path, default=FIXTURE / "project.zephproject")
    parser.add_argument("--profile", type=Path, default=FIXTURE / "browser.json")
    args = parser.parse_args()
    try:
        export_scene(args.project, args.profile, args.output_dir)
    except (OSError, ValueError) as exc:
        parser.exit(1, f"Browser scene export failed: {exc}\n")


if __name__ == "__main__":
    main()
