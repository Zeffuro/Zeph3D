"""Build a local Zeph3D browser player package."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from export_scene import export_scene


ROOT = Path(__file__).resolve().parent
TARGET = "wasm32-unknown-unknown"
BINDGEN_VERSION = "wasm-bindgen 0.2.126"
PACKAGE_FILES = (
    "geometry.bin", "guest.wasm", "index.html", "player.css", "player.js",
    "renderer.js", "renderer_bg.wasm", "scene.json", "texture.rgba",
)


def manifest(directory):
    content = []
    for name in PACKAGE_FILES:
        data = (directory / name).read_bytes()
        content.append([name, hashlib.sha256(data).hexdigest(), len(data)])
    canonical = json.dumps(content, separators=(",", ":")).encode("ascii")
    return {"version": 1, "id": hashlib.sha256(canonical).hexdigest(), "files": content}


def package(output, target_dir, bindgen, project, profile):
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"Select a new output directory: {output}")
    version = subprocess.check_output([bindgen, "--version"], text=True).strip()
    if version != BINDGEN_VERSION:
        raise ValueError(f"Expected {BINDGEN_VERSION}, saw {version}")
    environment = dict(os.environ, CARGO_TARGET_DIR=str(target_dir), CARGO_INCREMENTAL="0")
    subprocess.run(["cargo", "build", "--locked", "--offline", "--release", "--target", TARGET,
                    "--manifest-path", ROOT / "Cargo.toml"], check=True, env=environment)
    renderer = target_dir / TARGET / "release/zeph_browser_player.wasm"
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="zeph-browser-", dir=output.parent) as scratch:
        stage = Path(scratch) / "package"
        stage.mkdir()
        export_scene(project, profile, stage)
        subprocess.run([bindgen, renderer, "--target", "web", "--no-typescript",
                        "--out-dir", stage, "--out-name", "renderer"], check=True)
        subprocess.run(["rustc", ROOT / "guest.rs", "--crate-name", "zeph_browser_guest",
                        "--edition=2024", "--crate-type=cdylib", "--target", TARGET,
                        "-Copt-level=s", "-Clto", "-Cpanic=abort", "-Cstrip=symbols",
                        "-Clink-arg=-zstack-size=65536", "-Clink-arg=--max-memory=4194304",
                        "-o", stage / "guest.wasm"], check=True)
        for name in ("index.html", "player.css", "player.js"):
            shutil.copyfile(ROOT / "web" / name, stage / name)
        result = manifest(stage)
        (stage / "manifest.json").write_bytes((json.dumps(result, indent=2) + "\n").encode("utf-8"))
        stage.rename(output)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--target-dir", required=True, type=Path)
    parser.add_argument("--bindgen", required=True, type=Path)
    parser.add_argument("--project", type=Path, default=ROOT / "fixture/project.zephproject")
    parser.add_argument("--profile", type=Path, default=ROOT / "fixture/browser.json")
    args = parser.parse_args()
    result = package(args.output.absolute(), args.target_dir.resolve(), args.bindgen.resolve(strict=True),
                     args.project.resolve(strict=True), args.profile.resolve(strict=True))
    print(result["id"])


if __name__ == "__main__":
    main()
