"""Offline checks using synthetic GPUI receipts. No desktop or Unity launch."""
import copy
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import review_twins as t


def sample():
    a, b = [0., .21643962, 0., .976296], [.16953203, .21315141, -.037584346, .96146387]
    gesture = dict(before=[0, 25, 0], after=[20, 25, 0], quaternionBefore=a, quaternionAfter=b)
    start = "m_Modification.m_Modifications[7813200689646720730@09122e1349d26439bb5cd24d8cb5eae6:m_LocalRotation."
    changed = [dict(object=t.SPIN, property=start+axis+"].value", old=str(x), new=str(y))
               for axis, x, y in zip("xyzw", a, b)]
    changed.extend(dict(object=t.LIGHT, property=k, old=x, new=y) for k, (x, y) in t.LIGHT_EDITS.items())
    rot = dict(object=t.SPIN, property="Local rotation · axis XYZ", old="25° around (0, 1, 0)",
               new="31.916° around (0.617, 0.775, -0.137)")
    return gesture, dict(added=[t.ADDED], removed=[], changed=changed, rotations=[rot],
                         rotationPairs=[[a.copy(), b.copy()]], truncated=False)


def events(scene, base="a"*40, candidate="b"*40, merge="c"*40, tree="d"*40):
    proof = dict(checked=123, head=candidate, base=base, tree=tree)
    rows = []
    for i, (index, mode, turns) in enumerate(t.VIEWS):
        state = dict(id="idea-1", generation=1, axes=dict(index=index, mode=mode, turns=turns),
                     raw=i == 10, wide=i == 12, files=[t.SCENE], head=candidate, scene=copy.deepcopy(scene),
                     busy=False, discard=False, quick=False, confirm=None, available=True)
        rows.append(dict(index=i, step=t.STEPS[i], review=state))
    rows.append(dict(index=len(rows), step="finish", review=None))
    return rows, proof, dict(base=base, candidate=candidate, merge=merge)


def log(rows, proof, result):
    line = "MAGS_CHECK_PROOF " + json.dumps(proof)
    entries = ["MAGS_CHECK_REVIEW " + json.dumps(row) for row in rows]
    return [line] + entries[:-1] + [line, entries[-1], "MAGS_CHECK_RESULT " + json.dumps(result)]


class TwinReview(unittest.TestCase):
    def test_trace_and_owners(self):
        gesture, scene = sample()
        rows, proof, result = events(scene)
        self.assertEqual(t.trace(log(rows, proof, result), gesture), (result, proof["tree"]))

    def test_wrong_owner_incomplete_or_extraneous_changes(self):
        for change in (
            lambda s: s["changed"][0].update(object=t.LIGHT),
            lambda s: s["changed"][4].update(object=t.SPIN),
            lambda s: s["changed"][5].update(new="{fileID: 167173607}"),
            lambda s: s["changed"][6].update(property=s["changed"][7]["property"]),
            lambda s: s["changed"][3].update(old="0"),
            lambda s: s["rotationPairs"][0].reverse(),
            lambda s: s["changed"].pop(),
            lambda s: s["added"].append("Unrelated"),
            lambda s: s.update(truncated=True),
        ):
            gesture, scene = sample()
            change(scene)
            with self.subTest(change=change), self.assertRaises(ValueError):
                t.owners(scene, gesture)

    def test_stale_or_interrupted_input(self):
        for change in (
            lambda r: r[2]["review"]["axes"].update(mode="After"),
            lambda r: r[6]["review"].update(generation=2),
            lambda r: r[8]["review"].update(head="e"*40),
            lambda r: r[10]["review"].update(raw=False),
            lambda r: r[12]["review"].update(wide=False),
            lambda r: r[13]["review"].update(available=False),
            lambda r: r[-1].update(review={}),
            lambda r: r.pop(1),
        ):
            gesture, scene = sample()
            rows, proof, result = events(scene)
            change(rows)
            with self.subTest(change=change), self.assertRaises(ValueError):
                t.trace(log(rows, proof, result), gesture)
        gesture, scene = sample()
        lines = log(*events(scene))
        for bad in (lines[1:], lines + ["MAGS_CHECK_FAILED timeout"], [lines[0].replace("123", "124")] + lines[1:]):
            with self.assertRaises(ValueError):
                t.trace(bad, gesture)

    @unittest.skipUnless(os.environ.get("MAGS_TWINS_COPIES"), "requires saved North Pier receipt copies")
    def test_pinned_receipts_and_disposable_git(self):
        # Input consists of three copied evidence directories named menu, pair and prior.
        src = Path(os.environ["MAGS_TWINS_COPIES"]).resolve(strict=True)
        with tempfile.TemporaryDirectory() as tmp:
            sandbox = Path(tmp).resolve()
            dirs = []
            for name in ("menu", "pair", "prior"):
                dst = sandbox / name
                dst.mkdir()
                dirs.append(dst)
                for f in (("verified.json",) if name == "prior" else
                          ("verified.json", "before.unity", "after.unity", "scene.meta")):
                    (dst / f).write_bytes(t.read(src / name / f))
            files, gesture = t.evidence(*dirs)
            out = sandbox / "review"
            t.prepare(out, files, None)
            with self.assertRaises(FileExistsError):
                t.prepare(out, files, None)
            root = out / "Lab/review-disposable"
            (root / "Assets").mkdir(parents=True)
            (root / ".mags-disposable").touch()

            def git(*args):
                return subprocess.check_output(["git", *args], env=t.environment(out), cwd=root,
                                               text=True, timeout=10).strip()

            git("init", "--template=", "-q", "-b", "main")
            pair = out / "Lab/Library/ScenePair"
            shutil.copyfile(pair / "scene.meta", root / t.META)
            commits = []
            for name in ("before.unity", "after.unity"):
                shutil.copyfile(pair / name, root / t.SCENE)
                git("add", "--", "Assets")
                git("commit", "-q", "-m", name)
                commits.append(git("rev-parse", "HEAD"))
            a, b = commits
            tree = git("rev-parse", "HEAD^{tree}")
            merged = git("commit-tree", tree, "-p", a, "-p", b, "-m", "isolated test")
            git("update-ref", "refs/heads/main", merged, b)
            (out / "input.log").write_text("\n".join(log(*events(sample()[1], a, b, merged, tree))))
            result = t.verify(out, files, gesture)
            self.assertEqual(result["merge"], merged)
            self.assertIs(result["freshUnityImport"], False)
            git("update-ref", "refs/heads/main", b, merged)
            with self.assertRaises(ValueError):
                t.verify(out, files, gesture)
            swapped = git("commit-tree", tree, "-p", b, "-p", a, "-m", "wrong parents")
            git("update-ref", "refs/heads/main", swapped, b)
            (out / "input.log").write_text("\n".join(log(*events(sample()[1], a, b, swapped, tree))))
            with self.assertRaises(ValueError):
                t.verify(out, files, gesture)
            for f in (dirs[0] / "scene.meta", dirs[1] / "after.unity", dirs[2] / "verified.json"):
                missing = f.with_suffix(".held")
                f.rename(missing)
                f.symlink_to(missing)
                with self.assertRaises(ValueError):
                    t.evidence(*dirs)
                f.unlink()
                missing.rename(f)
            (dirs[2] / "verified.json").write_text("{}")
            with self.assertRaises(ValueError):
                t.evidence(*dirs)


if __name__ == "__main__":
    unittest.main()
