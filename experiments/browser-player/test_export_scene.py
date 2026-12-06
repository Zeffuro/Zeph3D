import json
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from export_scene import FIXTURE, export_scene


PROJECT = FIXTURE / "project.zephproject"
PROFILE = FIXTURE / "browser.json"


class SceneExportTests(unittest.TestCase):
    def test_fixture_exports_deterministically_from_cli_and_api(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            direct = root / "direct"
            direct.mkdir()
            export_scene(PROJECT, PROFILE, direct)
            cli = root / "cli"
            subprocess.run(
                [sys.executable, "-B", str(FIXTURE.parent / "export_scene.py"), str(cli)],
                cwd=root,
                check=True,
            )
            names = {"scene.json", "geometry.bin", "texture.rgba"}
            self.assertEqual({path.name for path in direct.iterdir()}, names)
            self.assertEqual({path.name for path in cli.iterdir()}, names)
            for name in names:
                self.assertEqual((direct / name).read_bytes(), (cli / name).read_bytes(), name)

            project = json.loads(PROJECT.read_text(encoding="utf-8"))
            scene = project["scenes"][0]
            cubes = [entity for entity in scene["geometry"]["entities"] if "visual" in entity]
            metadata = json.loads((direct / "scene.json").read_bytes())
            self.assertEqual(metadata["title"], scene["title"])
            self.assertEqual(metadata["spawn"], [0, 5])
            self.assertEqual(metadata["goal"], [0, -8, 0.9])
            self.assertEqual(metadata["bounds"], [-7, -9.5, 7, 5.5])
            self.assertEqual(metadata["version"], 1)

            vertices = list(struct.iter_unpack("<8f", (direct / "geometry.bin").read_bytes()))
            self.assertEqual(len(vertices), len(cubes) * 36)
            for index, cube in enumerate(cubes):
                position = cube["transform"]["translation"]
                scale = cube["transform"]["scale"]
                box = vertices[index * 36:(index + 1) * 36]
                for axis in range(3):
                    self.assertAlmostEqual(min(v[axis] for v in box), position[axis] - scale[axis], places=5)
                    self.assertAlmostEqual(max(v[axis] for v in box), position[axis] + scale[axis], places=5)
                for a, b, c in zip(box[::3], box[1::3], box[2::3]):
                    u = [b[i] - a[i] for i in range(3)]
                    v = [c[i] - a[i] for i in range(3)]
                    normal = [u[(i + 1) % 3] * v[(i + 2) % 3] - u[(i + 2) % 3] * v[(i + 1) % 3] for i in range(3)]
                    self.assertGreater(sum(normal[i] * (a[i] - position[i]) for i in range(3)), 0)
                x, y, z = position
                sx, sy, sz = scale
                self.assertFalse(
                    x - sx <= 0 <= x + sx and y - sy <= 1.6 <= y + sy and z - sz <= 5 and z + sz >= -8,
                    cube["id"],
                )

            width, height = metadata["texture_size"]
            texels = list(struct.iter_unpack("<4B", (direct / "texture.rgba").read_bytes()))
            self.assertEqual(len(texels), width * height)
            self.assertEqual(len(set(texels)), 2)
            self.assertNotEqual(texels[0], texels[width // 2])
            self.assertEqual(texels[0], texels[width * height - 1])

    def test_rejects_features_outside_static_cube_subset(self):
        for change, message in (
            ({"parent": "spawn"}, "without components"),
            ({"components": [{"id": "luau_script"}]}, "without components"),
            ({"visual": {"type": "mesh", "asset": "mesh/test"}}, "cube visual"),
            ({"transform": {"rotation_degrees": [0, 5, 0]}}, "rotation"),
            ({"transform": {"scale": [1, 0, 1]}}, "scale"),
            ({"transform": {"translation": [10000, 0, 0], "scale": [1e-6, 1, 1]}}, "f32 vertex precision"),
            ({"transform": {"translation": [float("nan"), 0, 0]}}, "translation"),
        ):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                project = json.loads(PROJECT.read_text(encoding="utf-8"))
                project["scenes"][0]["geometry"]["entities"][2].update(change)
                source = root / "project.zephproject"
                source.write_text(json.dumps(project), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, message):
                    export_scene(source, PROFILE, root / "out")
                self.assertFalse((root / "out").exists())

    def test_rejects_profile_mismatch(self):
        for change, message in (
            ({"tints": {}}, "no tint"),
            ({"bounds": [-7, -8, 7, 5.5]}, "circle falls outside bounds"),
            ({"bounds": [999999.991, -9.5, 999999.992, 5.5]}, "f32 gameplay precision"),
            ({"checker_rgba": [[242, 245, 248, 255], [211, 221, 226, 4]]}, "opaque"),
            ({"version": True}, "version must be 1"),
        ):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                profile = json.loads(PROFILE.read_text(encoding="utf-8"))
                profile.update(change)
                config = root / "browser.json"
                config.write_text(json.dumps(profile), encoding="utf-8")
                with self.assertRaisesRegex(ValueError, message):
                    export_scene(PROJECT, config, root / "out")
                self.assertFalse((root / "out").exists())

    def test_rejects_repeated_json_fields(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            profile = root / "browser.json"
            profile.write_text('{"bounds": [], "bounds": []}', encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "duplicate field 'bounds'"):
                export_scene(PROJECT, profile, root / "out")
            self.assertFalse((root / "out").exists())


if __name__ == "__main__":
    unittest.main()
