"""Synthetic probe replies and empty disposable prepare only. Never start an Editor."""
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import lighting_bake_scene as bake

PID = 9827
EPOCH = "b" * 32
SCOPE = "c" * 32


def fixture():
    return dict(pid=PID, nonce="a" * 32, scene=bake.SCENE, guid="d" * 32,
                sceneHash="e" * 64, metaHash="f" * 64, fingerprint="0" * 64,
                initialLighting="detached-unity-20201", running=False, assigned=False, hasData=False, clean=True, saves=0, starts=0,
                dirtyEvents=0, undos=0, observations=0)


def hierarchy():
    return dict(activeScene=bake.SCENE, epoch=EPOCH, playing=False, dirty=False, limited=False,
                sceneSet=SCOPE, revision=7, selection=None, rows=[
                    dict(name=name, depth=0, scene=bake.SCENE, prefab=False, id=f"GlobalObjectId_{index}")
                    for index, name in enumerate(["Main Camera", "GI receiver", "Study sun"])])


def proposal(receipt, plan, index):
    ticket = f"{index:032x}"
    return dict(scene=bake.SCENE, epoch=EPOCH, guid=receipt["guid"], scope=SCOPE, file=receipt["sceneHash"],
                ticket=ticket, dependency="7" * 32, plan=plan, giStatic=1, lightsChanged=1,
                settings=f"Assets/MAGS-{ticket}.lighting", output="Assets/Bake Study", copiesSettings=False,
                blocker="")


class FirstBake(unittest.TestCase):
    def test_preparation_is_empty_exclusive_and_bound_to_source(self):
        with tempfile.TemporaryDirectory() as temp:
            parent = Path(temp).resolve()
            lab = parent / "Lab"
            self.assertFalse(bake.prepare(lab)["sceneCreated"])
            self.assertFalse((lab / "Library").exists())
            self.assertFalse(list((lab / "Assets").glob("*.unity")))
            self.assertTrue(bake.valid_hex(bake.read(lab, bake.FLAG)["nonce"]))
            with self.assertRaises(RuntimeError):
                bake.prepare(lab)
            (lab / bake.SOURCE).write_text("changed")
            with self.assertRaises(RuntimeError):
                bake.setup_pins(lab)
            (parent / "ProjectSettings").mkdir()
            other = parent / "other"
            other.mkdir()
            with self.assertRaises(RuntimeError):
                bake.prepare(other / "Lab")

    def test_urp_first_import_defaults_are_paired_and_fingerprinted(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            (root / "Assets").mkdir()
            for name in (bake.SCENE, *bake.PIPELINE_DEFAULTS):
                (root / name).write_bytes(b"fixture")
                (root / (name + ".meta")).write_bytes(b"metadata")
            first = bake.assets(root)
            for name in bake.PIPELINE_DEFAULTS:
                (root / name).write_bytes(b"changed")
                self.assertNotEqual(first[name], bake.assets(root)[name])
            for name in ("Assets/Other.asset", "Assets/defaultVolumeProfile.asset.meta",
                         "Assets/Bake Study.lighting", "Assets/Lost.cs.meta"):
                # Case-only variants may resolve to the same file on a Mac.
                target = root / name
                if target.exists():
                    continue
                target.write_bytes(b"unexpected")
                with self.assertRaises(RuntimeError):
                    bake.assets(root)
                target.unlink()
            (root / (bake.PIPELINE_DEFAULTS[0] + ".meta")).unlink()
            with self.assertRaises((RuntimeError, FileNotFoundError)):
                bake.assets(root)

    def test_read_only_wire_and_late_observer(self):
        with tempfile.TemporaryDirectory() as temp:
            parent = Path(temp).resolve()
            lab = parent / "Lab"
            (lab / "Library").mkdir(parents=True)
            ready = fixture()
            lease = {"nonce": ready["nonce"]}
            files = {bake.SCENE: ready["sceneHash"], bake.SCENE + ".meta": ready["metaHash"]}
            (lab / bake.READY).write_text(json.dumps(ready))
            seen = []

            def peer(root, name, args, **kwargs):
                self.assertEqual(root, lab)
                index = len(seen)
                seen.append(name)
                if name == "ping":
                    self.assertEqual(args, {})
                    return dict(pid=PID, epoch=EPOCH, projectPath=str(lab), unityVersion="6000.5.10f1",
                                isPlaying=False, commands=[bake.COMMAND, bake.STATUS, "editor_objects"])
                if name == "editor_objects":
                    self.assertEqual(args, dict(action="snapshot", editorEpoch=EPOCH))
                    return hierarchy()
                if name == bake.STATUS:
                    self.assertEqual(args, dict(editorEpoch=EPOCH))
                    return dict(running=False)
                self.assertEqual(name, bake.COMMAND)
                self.assertEqual(args, dict(editorEpoch=EPOCH, op="review", plan=args["plan"]))
                return proposal(ready, args["plan"], index)

            def observe(_):
                self.assertEqual((lab / bake.STOP).read_text(), lease["nonce"])
                (lab / bake.FINAL).write_text(json.dumps(dict(ready, observations=77)))

            with patch.object(bake, "identity", return_value=lease), patch.object(bake, "assets", return_value=files), \
                    patch.object(bake, "call", side_effect=peer), patch.object(bake.time, "sleep", side_effect=observe):
                proof = bake.verify(lab, PID, parent / "positive")
                with self.assertRaises(RuntimeError):
                    bake.verify(lab, PID, parent / "duplicate")
            self.assertEqual(seen, ["ping", bake.STATUS, "editor_objects"] + [bake.COMMAND] * 6 +
                             [bake.STATUS, "editor_objects"])
            self.assertEqual(proof["uniqueReviews"], 6)
            self.assertEqual(proof["initialLighting"], "detached-unity-20201")
            self.assertFalse(proof["verifiedBakeOutput"])
            self.assertEqual(proof["bakesStarted"], 0)

    def test_only_unchanged_empty_or_detached_builtin_receipts_are_accepted(self):
        initial = fixture()
        files = {bake.SCENE: initial["sceneHash"], bake.SCENE + ".meta": initial["metaHash"]}
        for label in ("empty", "detached-unity-20201"):
            ready = dict(initial, initialLighting=label)
            bake.witness(ready, PID, initial["nonce"], files)
            bake.witness(dict(ready, observations=8), PID, initial["nonce"], files, ready)
        for label in (None, "", "detached-unity-20202", "cleared", "Assets/Data.asset", True):
            with self.subTest(label=label), self.assertRaises(RuntimeError):
                bake.witness(dict(initial, initialLighting=label), PID, initial["nonce"], files)
        with self.assertRaises(RuntimeError):
            bake.witness(dict(initial, initialLighting="empty", observations=1), PID, initial["nonce"], files, initial)
        with self.assertRaises(RuntimeError):
            bake.witness(dict(initial, hasData=True), PID, initial["nonce"], files)

    def test_rejects_mutated_or_unobserved_scene(self):
        ready = fixture()
        files = {bake.SCENE: ready["sceneHash"], bake.SCENE + ".meta": ready["metaHash"]}
        for field, value in dict(sceneHash="a" * 64, metaHash="b" * 64, nonce="f" * 32, saves=1, starts=1,
                                 assigned=True, undos=1, clean=False, dirtyEvents=1, running=True, hasData=True,
                                 fingerprint="a" * 64, pid=0, observations=0).items():
            changed = dict(ready, observations=9)
            changed[field] = value
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                bake.witness(changed, PID, ready["nonce"], files, ready)
        for field, value in dict(dirty=True, playing=True, epoch="f" * 32, limited=True,
                                 activeScene="Assets/Other.unity", rows=[]).items():
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                bake.scene_state(dict(hierarchy(), **{field: value}), EPOCH)

    def test_rejects_stale_or_unsafe_plan(self):
        ready = fixture()
        plan = bake.preset("Mixed", "Medium")
        review = proposal(ready, plan, 1)
        for key, value in dict(scene="other", ticket="missing", scope="other", guid="f" * 32, copiesSettings=True,
                               settings="other", epoch="e" * 32, file="2" * 64, giStatic=0, lightsChanged=2,
                               blocker="Existing output", plan=bake.preset("Baked", "Medium"), dependency="c" * 32,
                               output="Assets/North Pier").items():
            bad = copy.deepcopy(review)
            bad[key] = value
            with self.subTest(field=key), self.assertRaises(RuntimeError):
                bake.check_review(bad, plan, EPOCH, ready, SCOPE, set(), review["dependency"])
        with self.assertRaises(RuntimeError):
            bake.check_review(review, plan, EPOCH, ready, SCOPE, {review["ticket"]}, None)


if __name__ == "__main__":
    unittest.main()
