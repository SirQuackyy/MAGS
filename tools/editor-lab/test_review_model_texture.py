"""Synthetic merge receipts and local disposable Git only. No app or Editor."""
import copy
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import review_model_texture as review


def events(base, candidate, merge, tree):
    proof = dict(base=base, head=candidate, tree=tree, checked=876)
    frames = {k: [dict(hash=review.sha(f"{k}.{i}".encode()), size=[360, 286], different=804)
                  for i in range(4)] for k in ("before", "after")}
    entries = [("MAGS_CHECK_PROOF", proof), ("MAGS_MODEL_PIXELS", frames)]
    for i, step in enumerate(review.STEPS):
        row = None
        if step != "finish":
            view = dict(side=review.SIDES[i], angle=review.ANGLES[i], before=[True]*4, after=[True]*4)
            row = dict(id="lantern", generation=27, head=candidate, files=[review.MODEL], available=True,
                       busy=False, quick=False, confirm=None, discard=False,
                       model=dict(old=review.STATS, new=review.STATS, view=view))
        entries.append(("MAGS_CHECK_REVIEW", dict(step=step, index=i, review=row)))
        if step == "rv-merge":
            entries.append(("MAGS_CHECK_PROOF", proof.copy()))
    entries.append(("MAGS_CHECK_RESULT", dict(base=base, candidate=candidate, merge=merge)))
    return entries


def lines(log):
    return [f"{key} {json.dumps(row)}" for key, row in log]


class Receipts(unittest.TestCase):
    def setUp(self):
        self.log = events("a"*40, "b"*40, "c"*40, "d"*40)

    def test_complete_receipt(self):
        result, proof, frames = review.transcript(lines(self.log))
        self.assertEqual(result["candidate"], proof["head"])
        self.assertEqual(len(frames["after"]), 4)

    def test_refuses_lost_duplicate_or_reordered_frames_and_uncertain_results(self):
        for index in range(len(self.log)):
            with self.assertRaises(ValueError):
                review.transcript(lines(self.log[:index] + self.log[index+1:]))
        with self.assertRaises(ValueError):
            review.transcript(lines(self.log + self.log[:1]))
        with self.assertRaises(ValueError):
            review.transcript(lines(self.log) + ["MAGS_CHECK_FAILED interrupted"])

    def test_requires_one_owner_and_full_candidate_and_tree_at_both_checks(self):
        for key, value in [("generation", 28), ("head", "b"*12), ("head", "b"*39+"0"),
                           ("id", "another"), ("files", [review.SOURCE]), ("quick", True),
                           ("busy", True), ("confirm", "replace"), ("available", False)]:
            log = copy.deepcopy(self.log)
            log[10][1]["review"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                review.transcript(lines(log))
        for index in (0, -3):
            for key, value in [("base", "9"*40), ("head", "e"*40), ("tree", "5"*40), ("checked", 0)]:
                log = copy.deepcopy(self.log)
                log[index][1][key] = value
                with self.subTest(key=key, index=index), self.assertRaises(ValueError):
                    review.transcript(lines(log))

    def test_rejects_missing_duplicate_or_flat_model_cameras(self):
        for side in ("before", "after"):
            for key, value in [("hash", "short"), ("size", [286,360]), ("different", 0),
                               ("different", 360*286), ("different", True),
                               ("hash", self.log[1][1]["before"][1]["hash"])]:
                log = copy.deepcopy(self.log)
                log[1][1][side][3][key] = value
                with self.subTest(key=key, side=side), self.assertRaises(ValueError):
                    review.transcript(lines(log))
            log = copy.deepcopy(self.log)
            log[1][1][side].pop()
            with self.assertRaises(ValueError):
                review.transcript(lines(log))

    def test_size_or_camera_change_cannot_stand_in_for_texture_review(self):
        for field, bad in [("angle", 210), ("before", [1]*4), ("after", [True]*3), ("side", "Before")]:
            log = copy.deepcopy(self.log)
            log[4][1]["review"]["model"]["view"][field] = bad
            with self.assertRaises(ValueError):
                review.transcript(lines(log))
        log = copy.deepcopy(self.log)
        log[7][1]["review"]["model"]["new"] = "1.566 × 1.265 × 1.566 m"
        with self.assertRaises(ValueError):
            review.transcript(lines(log))


class Sources(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.source = Path(temp.name).resolve()
        self.old = self.source / "pass100/compound2-import"
        self.new = self.source / "pages62/mesh/unity"
        self.meta = f"fileFormatVersion: 2\nguid: {review.GUID}\n".encode()
        self.pair = (b"old opaque bytes", b"with embedded pigment")
        for root, data in zip((self.old, self.new), self.pair):
            model = root / "Lab" / review.SOURCE
            model.parent.mkdir(parents=True)
            model.write_bytes(data)
            model.with_suffix(".glb.meta").write_bytes(self.meta)
            (root / "Lab/.mags-disposable").touch()
            (root / "closed.exit").write_text("0\n")
        (self.new / "original.meta").write_bytes(self.meta)
        (self.new / "original.glb").write_bytes(self.pair[0])
        (self.new / "proof.glb").write_bytes(self.pair[1])
        pins = patch.multiple(review, OLD=review.sha(self.pair[0]), NEW=review.sha(self.pair[1]))
        pins.start()
        self.addCleanup(pins.stop)
        approval = dict(path=review.SOURCE, commit=review.PRIOR, sha256=review.NEW)
        imported = dict(path=review.SOURCE, sha256=review.NEW, guid=review.GUID, usable=True,
                        type="GameObject", meshes=1, epoch="42038227cf334cc7b83a0243b251a053")
        (self.new / "approval.json").write_text(json.dumps(approval))
        (self.new / "attached-model.json").write_text(json.dumps(imported))
        (self.new / "approved-delta.txt").write_text(
            f"< {review.OLD} Lab/{review.SOURCE}\n---\n> {review.NEW} Lab/{review.SOURCE}\n")

    @patch.object(review, "check_models")
    def test_both_meta_copies_and_all_approved_bytes_are_required(self, _):
        self.assertEqual(review.inputs(self.source), self.pair)
        for path in [root / "Lab" / (review.SOURCE + suffix)
                     for root in (self.old, self.new) for suffix in ("", ".meta")] + [
                         self.new / "original.meta", self.new / "proof.glb", self.new / "original.glb",
                         self.new / "approved-delta.txt", self.new / "approval.json", self.new / "attached-model.json"]:
            saved = path.read_bytes()
            path.write_bytes(saved + b".glb")
            with self.subTest(file=path.name), self.assertRaises(ValueError):
                review.inputs(self.source)
            path.write_bytes(saved)
        self.assertEqual(review.inputs(self.source), self.pair)

    @patch.object(review, "check_models")
    def test_refuses_links_open_lab_old_output_or_output_under_source(self, _):
        with patch.object(subprocess, "run") as run:
            with self.assertRaises(ValueError):
                review.replay(self.source, self.old / "Lab/newfolder", Path("/bin/sh"))
            with self.assertRaises(FileExistsError):
                review.replay(self.source, self.source, Path("/bin/sh"))
            run.assert_not_called()
        (self.new / "closed.exit").write_text("1")
        with self.assertRaises(ValueError):
            review.inputs(self.source)
        (self.new / "closed.exit").write_text("0")
        proof = self.new / "proof.glb"
        proof.unlink()
        proof.symlink_to(self.new / "Lab" / review.SOURCE)
        with self.assertRaises(ValueError):
            review.inputs(self.source)

    def test_unchanged_geometry_and_specified_texture_coordinates(self):
        def glb(document, body):
            text = json.dumps(document).encode()
            return (b"glTF\2\0\0\0" + struct.pack("<II", len(text)+28+len(body), len(text))
                    + b"JSON" + text + struct.pack("<I", len(body)) + b"BIN\0" + body)
        bitmap = b"."*16 + struct.pack(">II", 256, 224)
        doc = dict(nodes=[dict(name="Pier Lantern", mesh=0)], accessors=[dict(count=672), {}],
                   materials=[dict(name="Forge Tint")])
        original = glb(doc, b"geometry")
        doc.update(materials=[dict(name="Ceramic", pbrMetallicRoughness=dict(
            baseColorTexture=dict(index=0, texCoord=1)))],
            meshes=[dict(primitives=[dict(attributes=dict(TEXCOORD_1=3))])],
            textures=[dict(source=0)], images=[dict(mimeType="image/png", bufferView=0)],
            bufferViews=[dict(byteOffset=8, byteLength=len(bitmap))])
        with patch.object(review, "PNG", review.sha(bitmap)):
            review.check_models(original, glb(doc, b"geometry"+bitmap))
            with self.assertRaises(ValueError):
                review.check_models(original, glb(doc, b"GEOMETRY"+bitmap))
            doc["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["texCoord"] = 0
            with self.assertRaises(ValueError):
                review.check_models(original, glb(doc, b"geometry"+bitmap))


class LocalMerge(unittest.TestCase):
    def test_private_two_parent_git_merge_and_same_tree_late_head(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        out = Path(temp.name).resolve()
        lab = out / "Lab"
        root = lab / "review-test"
        (root / "Assets").mkdir(parents=True)
        (root / ".mags-disposable").touch()
        (lab / ".mags-disposable").touch()
        pair = (b"old bytes", b"new bytes")
        models = lab / "Library/ModelPair"
        models.mkdir(parents=True)
        (models / "before.glb").write_bytes(pair[0])
        (models / "after.glb").write_bytes(pair[1])
        target = root / review.MODEL
        env = review.environment(out)

        def git(*args):
            return subprocess.check_output(["git", *args], env=env, cwd=root, timeout=10).decode().strip()

        git("init", "--template=", "-q", "-b", "main")
        target.write_bytes(pair[0])
        git("add", review.MODEL)
        git("commit", "-qm", "base")
        base = git("rev-parse", "HEAD")
        git("checkout", "-qb", "candidate")
        target.write_bytes(pair[1])
        git("commit", "-qam", "proposed")
        head, tree = git("rev-parse", "HEAD"), git("rev-parse", "HEAD^{tree}")
        git("checkout", "-q", "main")
        git("merge", "-q", "--no-ff", "candidate", "-m", "merge")
        merged = git("rev-parse", "HEAD")
        (out / "input.log").write_text("\n".join(lines(events(base, head, merged, tree))))
        with patch.multiple(review, OLD=review.sha(pair[0]), NEW=review.sha(pair[1])):
            self.assertFalse(review.verify(out, pair)["currentUnityImport"])
            (models / "before.glb").write_bytes(pair[1])
            with self.assertRaises(ValueError):
                review.verify(out, pair)
            (models / "before.glb").write_bytes(pair[0])
            git("commit", "-q", "--allow-empty", "-m", "late head")
            self.assertEqual(tree, git("rev-parse", "HEAD^{tree}"))
            with self.assertRaises(ValueError):
                review.verify(out, pair)
