"""Prepare a Quaternius Standard animation for Kenney Mini Characters 1.0 Male C."""

import argparse
import hashlib
import json
import math
import os
import struct
import sys
import tempfile
import zipfile
from pathlib import Path


MODEL = "Models/GLB format/character-male-c.glb"
PALETTE = "Models/GLB format/Textures/colormap.png"
DONOR = "Universal Animation Library[Standard]/Unreal-Godot/UAL1_Standard.glb"
MODEL_SHA = "672a6506f7475bbd655da1d7ff712c1729a430f134c62385a4e5d3c1378acb40"
PALETTE_SHA = "0d4947d34ff32acf4a359c7f22ca784e057e7e72f622170a9a77b6fc88fdb70e"
DONOR_SHA = "69591853d817488edaa8fd9bf8fc1d821eaeaf789f8627b3cd23b41c4ed67997"
IDENTITY = (0, 0, 0, 1)
ZERO = (0, 0, 0)
JOINTS = {
    "torso": "spine_03",
    "head": "Head",
    "arm-left": "upperarm_l",
    "arm-right": "upperarm_r",
    "leg-left": "thigh_l",
    "leg-right": "thigh_r",
}


def checked(data, digest, label):
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unrecognized {label}. This preset needs the versions listed in the README.")
    return data


def member(archive, name, size):
    entry = archive.getinfo(name)
    if entry.file_size != size:
        raise ValueError(f"Unexpected size for {name}. Check the pack version.")
    return archive.read(entry)


def unpack_glb(data):
    size = struct.unpack_from("<I", data, 12)[0]
    return json.loads(data[20:20 + size]), data[28 + size:]


def pack_glb(doc, binary):
    chunk = json.dumps(doc, separators=(",", ":"), ensure_ascii=False).encode()
    chunk += b" " * (-len(chunk) % 4)
    binary += b"\0" * (-len(binary) % 4)
    header = struct.pack("<4sIII4s", b"glTF", 2, 28 + len(chunk) + len(binary), len(chunk), b"JSON")
    return header + chunk + struct.pack("<I4s", len(binary), b"BIN\0") + binary


def prepare_model(path):
    with zipfile.ZipFile(path) as archive:
        model = checked(member(archive, MODEL, 263104), MODEL_SHA, "Kenney model")
        palette = checked(member(archive, PALETTE, 8706), PALETTE_SHA, "Kenney palette")
    doc, binary = unpack_glb(model)
    # This edition's untransformed head and body share the same joints and bind matrices.
    doc["meshes"][0]["primitives"].extend(doc["meshes"].pop()["primitives"])
    doc["nodes"][0]["children"].remove(9)
    doc["nodes"].pop()
    doc["skins"].pop()
    image = doc["images"][0]
    del image["uri"]
    image.update(bufferView=len(doc["bufferViews"]), mimeType="image/png")
    doc["bufferViews"].append({"buffer": 0, "byteOffset": len(binary), "byteLength": len(palette)})
    binary += palette
    doc["buffers"][0]["byteLength"] = len(binary)
    return doc, pack_glb(doc, binary)


def read_library(path):
    if path.suffix.lower() == ".zip":
        with zipfile.ZipFile(path) as archive:
            data = member(archive, DONOR, 7618436)
    else:
        if path.stat().st_size != 7618436:
            raise ValueError("Select UAL1_Standard.glb from Unreal-Godot (in-place), or its Standard ZIP.")
        data = path.read_bytes()
    return unpack_glb(checked(data, DONOR_SHA, "Quaternius in-place GLB"))


def multiply(a, b):
    x, y, z, w = a
    u, v, s, t = b
    return (w * u + x * t + y * s - z * v, w * v - x * s + y * t + z * u,
            w * s + x * v - y * u + z * t, w * t - x * u - y * v - z * s)


def unit(q):
    length = math.hypot(*q)
    return tuple(value / length for value in q)


def inverse(q):
    return (-q[0], -q[1], -q[2], q[3])


def world_pose(doc, channels, frame):
    pose = {}

    def visit(index, parent_position, parent_rotation):
        node = doc["nodes"][index]
        def local(key, default):
            curve = channels.get((index, key))
            return node.get(key, default) if curve is None else curve[frame]

        rotation = unit(multiply(parent_rotation, local("rotation", IDENTITY)))
        offset = multiply(multiply(parent_rotation, (*local("translation", ZERO), 0)), inverse(parent_rotation))
        position = tuple(a + b for a, b in zip(parent_position, offset))
        pose[node["name"]] = (position, rotation)
        for child in node.get("children", []):
            visit(child, position, rotation)

    for root in doc["scenes"][doc.get("scene", 0)]["nodes"]:
        visit(root, ZERO, IDENTITY)
    return pose


def floats(doc, binary, index):
    accessor = doc["accessors"][index]
    view = doc["bufferViews"][accessor["bufferView"]]
    start = view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
    width = {"SCALAR": 1, "VEC3": 3, "VEC4": 4}[accessor["type"]]
    fmt = struct.Struct("<" + "f" * width)
    stride = view.get("byteStride", fmt.size)
    return [fmt.unpack_from(binary, start + i * stride) for i in range(accessor["count"])]


def curves(doc, binary, name):
    clips = {clip["name"]: clip for clip in doc["animations"]}
    if name not in clips:
        raise ValueError(f"Unknown clip {name!r}. Choose from " + ", ".join(clips))
    clip = clips[name]
    channels = {}
    times = None
    for channel in clip["channels"]:
        target = channel["target"]
        sampler = clip["samplers"][channel["sampler"]]
        keys = floats(doc, binary, sampler["input"])
        if times is None:
            times = keys
        if keys != times or sampler.get("interpolation", "LINEAR") != "LINEAR":
            raise ValueError("The preset needs synchronized LINEAR keys.")
        values = floats(doc, binary, sampler["output"])
        if target["path"] == "scale":
            if any(abs(x - 1) > 0.0001 for scale in values for x in scale):
                raise ValueError(f"{name} contains animated scale outside this preset.")
        else:
            channels[target["node"], target["path"]] = values
    return times, channels


def prepare_clip(source, binary, target, name):
    times, channels = curves(source, binary, name)
    source_rest = world_pose(source, {}, 0)
    target_rest = world_pose(target, {}, 0)
    # Both models face +Z in the same T stance. Scale hip sway by the target hip height.
    height_ratio = target_rest["leg-left"][0][1] / source_rest["thigh_l"][0][1]
    tracks = {(joint, "rotation"): [] for joint in JOINTS}
    tracks["root", "translation"] = []
    nodes = [dict(node) for node in target["nodes"] if "mesh" not in node]
    nodes[0]["children"] = [1]
    names = {node["name"]: i for i, node in enumerate(nodes)}
    parents = {nodes[child]["name"]: node["name"] for node in nodes for child in node.get("children", [])}

    for frame in range(len(times)):
        pose = world_pose(source, channels, frame)
        pelvis = pose["pelvis"][0]
        neutral = source_rest["pelvis"][0]
        tracks["root", "translation"].append(tuple((a - b) * height_ratio for a, b in zip(pelvis, neutral)))
        world = {}
        for joint, donor in JOINTS.items():
            # Convert model-space change from bind pose, then remove the animated target parent.
            delta = multiply(pose[donor][1], inverse(source_rest[donor][1]))
            world[joint] = unit(multiply(delta, target_rest[joint][1]))
        for joint, rotation in world.items():
            parent = parents[joint]
            local = unit(multiply(inverse(world.get(parent, target_rest[parent][1])), rotation))
            track = tracks[joint, "rotation"]
            if track and sum(a * b for a, b in zip(track[-1], local)) < 0:
                local = tuple(-value for value in local)
            track.append(local)

    animation = {"name": name, "samplers": [], "channels": []}
    result = {"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
              "nodes": nodes, "animations": [animation], "bufferViews": [], "accessors": []}
    data = bytearray()

    def accessor(values, kind):
        offset = len(data)
        fmt = struct.Struct("<" + "f" * len(values[0]))
        for row in values:
            data.extend(fmt.pack(*row))
        index = len(result["accessors"])
        result["bufferViews"].append({"buffer": 0, "byteOffset": offset, "byteLength": len(data) - offset})
        result["accessors"].append({"bufferView": index, "componentType": 5126, "type": kind, "count": len(values)})
        return index

    clock = accessor(times, "SCALAR")
    result["accessors"][clock].update(min=times[0], max=times[-1])
    for (joint, path), values in tracks.items():
        output = accessor(values, "VEC4" if path == "rotation" else "VEC3")
        animation["channels"].append({"sampler": len(animation["samplers"]), "target": {"node": names[joint], "path": path}})
        animation["samplers"].append({"input": clock, "output": output, "interpolation": "LINEAR"})
    result["buffers"] = [{"byteLength": len(data)}]
    return pack_glb(result, bytes(data))


def matches_existing(path, data):
    try:
        identical = path.stat().st_size == len(data) and path.read_bytes() == data
    except FileNotFoundError:
        return False
    if not identical:
        raise ValueError(f"{path} already contains different data. Choose another output directory.")
    return True


def save_new(path, data):
    if matches_existing(path, data):
        return
    fd, filename = tempfile.mkstemp(dir=path.parent)
    temporary = Path(filename)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
        try:
            # Publish complete bytes without replacing another author's output.
            if os.name == "nt":
                temporary.rename(path)
            else:
                os.link(temporary, path)
        except FileExistsError:
            if not matches_existing(path, data):
                raise
    finally:
        temporary.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kenney_zip", type=Path, help="Kenney Mini Characters 1.0 ZIP")
    parser.add_argument("quaternius", type=Path, help="Standard library ZIP or in-place Unreal-Godot GLB")
    parser.add_argument("output", type=Path, help="directory for the character and the external clip")
    parser.add_argument("--clip", default="Dance_Loop", help="exact source animation name (default: Dance_Loop)")
    args = parser.parse_args()
    target, model = prepare_model(args.kenney_zip)
    source, binary = read_library(args.quaternius)
    clip = prepare_clip(source, binary, target, args.clip)
    outputs = {args.output / "Kenney Male C.glb": model, args.output / f"Kenney {args.clip}.glb": clip}
    for path, data in outputs.items():
        matches_existing(path, data)
    args.output.mkdir(parents=True, exist_ok=True)
    for path, data in outputs.items():
        save_new(path, data)
        print(path)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, zipfile.BadZipFile) as error:
        sys.exit(f"Could not prepare clip: {error}")
