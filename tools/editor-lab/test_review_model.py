"""Malformed model review receipts cannot establish approval or a matching merge."""
import copy
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from review_model import MODEL, sha, verify


class CompareModels(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        lab = Path(temp.name)
        self.root = lab / "review-1"
        (self.root / "Assets").mkdir(parents=True)
        (self.root / MODEL).write_bytes(b"after")
        pair = lab / "Library/ModelPair"
        pair.mkdir(parents=True)
        self.files = [pair / "before.glb", pair / "after.glb"]
        for file, value in zip(self.files, [b"before", b"after"]):
            file.write_bytes(value)
        self.hashes = tuple(sha(f.read_bytes()) for f in self.files)
        self.frames = {key:[dict(hash=sha(f"{i}{key}".encode()), different=1200, size=[360,286])
                           for i in range(4)] for key in ("before","after")}
        self.commits = dict(base="a", candidate="b", merge="m")
        self.reads = {("show","-s","--format=%P","m"): "a b", ("diff","--name-only","a","m"): MODEL}
        self.reads[("rev-parse","HEAD")] = "m"
        for rev in ("a","b","m","HEAD"):
            self.reads[("rev-parse",rev+":"+MODEL)] = "before" if rev == "a" else "after"
            self.reads[("rev-parse",rev+"^{tree}")] = "tree"
        for f in self.files:
            self.reads[("hash-object","--no-filters",str(f))] = f.stem
        self.steps = []
        for step, angle, side in zip(
                ["prev","next","next","before","after","compare","next","all","merge"],
                [None,300,30,120,120,120,120,210,None],
                ["Compare"]*4 + ["Before","After"] + ["Compare"]*3):
            view = dict(before=[True]*4,after=[True]*4,angle=angle,side=side)
            model = dict(view=view,old="1.080 × 1.860 × 1.080 m",new="1.566 × 1.265 × 1.566 m")
            review = dict(files=[MODEL],head="b",generation=3,model=model)
            self.steps.append(dict(step="rv-merge" if step == "merge" else "rv-model-"+step,review=review))
        self.steps.append(dict(step="finish",review=None))

    def check(self, steps):
        verify(self.root, steps, self.commits, lambda *args: self.reads[args], self.hashes, self.frames)

    def test_pair_and_all_four_angles(self):
        self.check(self.steps)

    def test_missed_orbit_changed_measurement_lost_view_and_new_selection(self):
        for which in ("angle","new","before","generation","head","files"):
            steps = copy.deepcopy(self.steps)
            row = steps[3]["review"]
            if which in ("angle", "before"):
                row["model"]["view"][which] = 30 if which == "angle" else [True]*3
            elif which == "new":
                row["model"]["new"] = row["model"]["old"]
            else:
                row[which] = None
            with self.assertRaises(ValueError, msg=which):
                self.check(steps)

    def test_missing_blank_or_repeated_frame(self):
        for wrong in [None, dict(self.frames["after"][2], different=0), self.frames["before"][2]]:
            self.frames["after"][2] = wrong
            with self.assertRaises(ValueError):
                self.check(self.steps)

    def test_unrelated_merge_and_changed_model(self):
        for key in [("rev-parse","HEAD"), ("show","-s","--format=%P","m"), ("rev-parse","m^{tree}"),
                    ("rev-parse","HEAD:"+MODEL), ("rev-parse","a:"+MODEL)]:
            value = self.reads[key]
            self.reads[key] = "wrong"
            with self.assertRaises(ValueError):
                self.check(self.steps)
            self.reads[key] = value
        (self.root / MODEL).write_bytes(b"later")
        with self.assertRaises(ValueError):
            self.check(self.steps)
