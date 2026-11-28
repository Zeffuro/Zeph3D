import argparse
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]
CRATES = (
    ("zeph-render", "Gameplay components and typed project edits"),
    ("zeph-scene", "Scene data and entity components"),
    ("zeph-schedule", "Fixed-step scheduling"),
)


def build():
    parser = argparse.ArgumentParser(description="Build the Zeph3D manual and Rust API reference.")
    parser.add_argument("--offline", action="store_true", help="Use cached Cargo dependencies.")
    args = parser.parse_args()
    cargo = ["cargo", "doc", "--locked", "--no-deps", "--target-dir", "target"]
    if args.offline:
        cargo.append("--offline")
    for crate, _ in CRATES:
        cargo.extend(["-p", crate])
    subprocess.run(cargo, cwd=ROOT, check=True)
    subprocess.run(["mdbook", "build"], cwd=ROOT, check=True)
    print("Manual: target/doc/manual/index.html")


if __name__ == "__main__":
    build()
