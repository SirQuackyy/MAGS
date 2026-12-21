"""Offline channel-buffer and transcript tests. No app, Editor, credentials or project."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from types import SimpleNamespace

import model_maps as maps
from model_uv import run, vector


def trace(change=None):
    lines = []
    for i, (step, mode) in enumerate(zip(maps.STEPS, maps.MODES)):
        frame = {2: "normal", 3: "metallic", 4: "roughness", 5: "second", 7: "occlusion", 9: "uv1", 11: "model"}.get(i)
        if frame:
            lines.append("MAGS_UV_CAPTURE " + frame)
        hits = dict(model=[100, 30, 50, 26], uv0=[160, 30, 50, 26], uv1=[220, 30, 50, 26],
                    **{"material-maps": [280, 30, 55, 26]})
        sample = dict(mode=mode, orbit=([30, 15, 1] if i == 0 else [54, 21, 1]), hits=hits,
                      skipped=False, partial=False, flagged=False, map=None)
        if mode == "model":
            hits["canvas"] = [100, 80, 512, 400]
        elif mode == "uv1":
            sample.update(mapped=224, faces=224, collapsed=0, tiled=0)
        else:
            sample["map"] = maps.expected(mode)
            hits.update({"map-metallic": [190, 100, 80, 27], "map-roughness": [275, 100, 80, 27],
                         "material-image": [100, 130, 512, 370]})
            if mode != "roughness1":
                hits["map-occlusion"] = [365, 100, 80, 27]
                hits["map-normal"] = [100, 100, 80, 27]
                hits["material-next"] = [560, 62, 24, 27]
            else:
                hits["material-prev"] = [100, 62, 24, 27]
        row = dict(before=step, sha=maps.HASH, sample=sample, sameLoad=True, window=[1180, 740])
        if change:
            change(i, row)
        lines.append("MAGS_UV " + json.dumps(row))
    return "\n".join(lines + ["MAGS_UV_DONE"])


class MaterialReplay(unittest.TestCase):
    def test_desktop_and_python_expect_the_same_occlusion_fixture(self):
        root = Path(__file__).resolve().parents[2]
        source = (root / "crates/gamedev-studio/src/app/editor/outputs/model_uv_input.rs").read_text()
        self.assertIn(f"const MAP_BYTES: u64 = {maps.GLB_BYTES};", source)
        self.assertIn(f'const MAP_HASH: &str = "{maps.HASH}";', source)
        self.assertEqual(maps.GLB_BYTES, 78288)

    def test_distinct_normal_metallic_roughness_and_second_same_named_material(self):
        rows = maps.verify(trace(), vector)
        self.assertEqual(len(rows), 12)
        images = [r["sample"]["map"]["bgra"] for r in rows[2:6]]
        self.assertEqual(len(set(images)), 4)
        self.assertEqual(images, [
            "b123f820de9446bfd01b1577b82123d146747c006e74d55232505a2d6971a8b8",
            "e80b9062f3f6e1229944d5e7179a51302cb572cfa529620207d1e77c35927051",
            "99dd0c343f0531380f8107898179ca7629e96caa3bdfe0b7546efc701a5957f2",
            "f5f3a45e7d411e4f3593fa21ec7555b0fdef0f87a5f4ea605d446759e10c0fe6",
        ])

    def test_shared_mask_keeps_its_own_uv_set_strength_and_red_plane(self):
        card = maps.verify(trace(), vector)[7]["sample"]["map"]
        self.assertEqual((card["uv"], card["factor"], card["source"]), (1, .625, 2))
        self.assertEqual(card["bgra"], "0c1bcf8e94b9162254c70e18e69b22cfa213e28e9ae3183bb2d3455f9dd02ce0")
        for change in [dict(uv=0), dict(factor=.5), dict(bgra=maps.expected("metallic0")["bgra"])]:
            with self.assertRaises(ValueError):
                maps.verify(trace(lambda i, r: i == 7 and r["sample"]["map"].update(change)), vector)
        with self.assertRaises(ValueError):
            maps.verify(trace(lambda i, r: i == 5 and r["sample"]["hits"].update({"map-occlusion": [1, 1, 50, 25]})), vector)

    def test_wrong_data_channel_material_slot_factor_or_alpha_is_rejected(self):
        for key, bad in [("source", 1), ("material", False), ("material", 1), ("factor", .25),
                         ("original", [128, 64]), ("partial", True), ("bgra", maps.expected("roughness0")["bgra"])]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                maps.verify(trace(lambda i, r: i == 3 and r["sample"]["map"].update({key: bad})), vector)

    def test_capture_order_bounds_availability_and_owner_must_match(self):
        raw = trace()
        for bad in [raw.replace("MAGS_UV_CAPTURE metallic", ""), raw.replace(maps.HASH, "wrong", 1),
                    raw + "\nMAGS_UV_DONE", raw.replace('"sameLoad": true', '"sameLoad": false', 1),
                    raw.replace('"mapped": 224', '"mapped": 200'), raw.replace("54, 21", "53, 21", 1),
                    trace(lambda i, r: i == 5 and r["sample"]["hits"].update({"map-normal": [5, 5, 80, 25]})),
                    trace(lambda i, r: i == 4 and r["sample"]["hits"].pop("material-image"))]:
            with self.assertRaises(ValueError):
                maps.verify(bad, vector)

    def test_source_replacement_prevents_any_launch(self):
        with tempfile.TemporaryDirectory() as folder, patch("model_uv.subprocess.Popen") as spawn:
            root = Path(folder).resolve()
            model = root / "changed.glb"
            model.write_bytes(bytes(26320))
            with self.assertRaises(ValueError):
                run(SimpleNamespace(model=model, out=root / "new", maps=True, binary=Path(__file__), capture=Path(__file__)))
            spawn.assert_not_called()
            self.assertFalse((root / "new").exists())


if __name__ == "__main__":
    unittest.main()
