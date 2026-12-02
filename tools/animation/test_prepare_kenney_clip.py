import math
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import prepare_kenney_clip as preset


class PrepareClipTests(unittest.TestCase):
    def test_collapsed_ancestors_and_rotated_bind_axes(self):
        half = math.sqrt(0.5)
        turn_x = (half, 0, 0, half)
        turn_y = (0, half, 0, half)
        turn_z = (0, 0, half, half)
        target_nodes = [
            {"name": "character-male-c", "children": [1]},
            {"name": "root", "children": [2, 3, 4]},
            {"name": "leg-left", "translation": [0.1, 0.2, 0]},
            {"name": "leg-right"}, {"name": "torso", "children": [5, 6, 7]},
            {"name": "arm-left"}, {"name": "arm-right"}, {"name": "head"},
        ]
        source_nodes = [
            {"name": "pelvis", "translation": [0, 1, 0], "children": [1, 2, 3]},
            {"name": "thigh_l"}, {"name": "thigh_r"},
            {"name": "spine_03", "children": [4, 5, 6]}, {"name": "Head"},
            {"name": "upperarm_r"}, {"name": "clavicle_l", "rotation": turn_z, "children": [7]},
            {"name": "upperarm_l"},
        ]
        source = {"nodes": source_nodes, "scenes": [{"nodes": [0]}]}
        target = {"nodes": target_nodes, "scenes": [{"nodes": [0]}]}
        channels = {(0, "translation"): [(0, 1, 0), (0.25, 1, 0)],
                    (3, "rotation"): [preset.IDENTITY, turn_x], (7, "rotation"): [preset.IDENTITY, turn_x]}
        with patch.object(preset, "curves", return_value=([(0,), (1,)], channels)):
            doc, binary = preset.unpack_glb(preset.prepare_clip(source, b"", target, "Turn"))

        clip = doc["animations"][0]
        tracks = {}
        for channel in clip["channels"]:
            sampler = clip["samplers"][channel["sampler"]]
            node = doc["nodes"][channel["target"]["node"]]
            tracks[node["name"]] = preset.floats(doc, binary, sampler["output"])
        # The unmapped clavicle turns the source arm's X axis into the target's Y axis.
        for name, end in (("torso", turn_x), ("arm-left", turn_y), ("arm-right", preset.IDENTITY)):
            for value, expected in zip(tracks[name][0], preset.IDENTITY):
                self.assertAlmostEqual(value, expected)
            for value, expected in zip(tracks[name][1], end):
                self.assertAlmostEqual(value, expected)
        self.assertAlmostEqual(tracks["root"][1][0], 0.05)

    def test_concurrent_output_conflict(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "Dance.glb"

            def other_writer(source, destination):
                destination.write_bytes(b"existing work")
                raise FileExistsError(destination)

            publish = "pathlib.Path.rename" if os.name == "nt" else "os.link"
            with patch(publish, other_writer), self.assertRaisesRegex(ValueError, "different data"):
                preset.save_new(path, b"prepared")
            self.assertEqual(path.read_bytes(), b"existing work")
            self.assertEqual(list(path.parent.iterdir()), [path])


if __name__ == "__main__":
    unittest.main()
