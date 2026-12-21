"""Offline checks only. Synthetic test inputs never launch a GUI, compiler or Editor."""
import copy
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import receipt as r


class ArchiveCase(unittest.TestCase):
    def setUp(self):
        a, b = "a"*40, "b"*40
        lines = [dict(kind="removed", oldNo=1, newNo=None, text=r.BEFORE.decode().rstrip()),
                 dict(kind="added", oldNo=None, newNo=1, text=r.AFTER.decode().rstrip())]
        hunk = dict(oldStart=1, newStart=1, oldLines=1, newLines=1, header="", lines=lines)
        f = dict(path=r.seed.CODE, oldPath=None, status="modified", kind="cSharp", binary=False,
                 lfs=False, insertions=1, deletions=1, hunks=[hunk], truncated=False,
                 oldOid="a869c28495266ce277963307009946887ad25470",
                 newOid="1251d221d39d2526157f180fbdcd59151694da07",
                 oldSize=11, newSize=54, newLineCount=1, yaml=None)
        d = dict(base=a, head=b, files=[f], insertions=1, deletions=1)
        p = self.packet = dict(format="mags-quick-compile-v1", diff=d, checked=120, stage="Compile",
            result="Passed", editor=r.seed.EDITOR_SHA, producer="1"*64, log="2"*64, branch="main",
            proof="3"*64, seed="4"*64, failed="c"*40, tree="d"*40)
        self.raw = json.dumps(p).encode()
        self.sha = r.digest(self.raw)
        self.compiles = [dict(seed=p["seed"], editor=p["editor"], result=result, log=log)
                         for result, log in [("CS0103", "5"*64), ("Passed", p["log"])]]
        self.export = dict(sha256=self.sha, base=a, head=b, blob=f["newOid"], tree=p["tree"],
                           checked=120, log=p["log"], producer=p["producer"], decisions=0)
        self.trace = []
        self.states = []
        for i, action in enumerate(r.STEPS):
            if i == 4:
                self.trace.append(("MAGS_ARCHIVE_STALE", "callback-refused"))
            painted = {"rv-receipt": "Compile passed"}
            if i in (1, 3):
                painted.update({"receipt-project": a, "receipt-head": b,
                                "receipt-editor": p["editor"], "receipt-log": p["log"]})
            state = dict(index=i, step=action, generation=45 if i < 4 else 46,
                         digest=self.sha, base=a, head=b, checked=120, path=f["path"], blob=f["newOid"],
                         selected=0 if i in (1, 3) else None, painted=painted, range=[a, b], target=False,
                         synthetic=False)
            self.states.append(state)
            self.trace += [("MAGS_ARCHIVE_REVIEW", state), ("MAGS_ARCHIVE_CLICK", action)]
        self.trace.append(("MAGS_ARCHIVE_RESULT", dict(digest=self.sha, closed=True, decisions=0, rechecks=0)))

    def producer(self):
        items = [f"test {r.TEST} ... "]
        items += ["MAGS_UNITY_COMPILER " + json.dumps(c) for c in self.compiles]
        items += ["MAGS_QUICK_ARCHIVE " + json.dumps(self.export), "test result: ok. 1 passed; 0 failed;"]
        return "\n".join(items).encode()

    def verify(self):
        return r.verify_producer(self.packet, self.sha, self.producer(), "1"*64, "4"*64)

    def ui(self):
        lines = [tag+" "+(val if isinstance(val, str) else json.dumps(val)) for tag, val in self.trace]
        return r.verify_desktop(self.packet, self.sha, lines)

    def test_complete_offline_packet(self):
        r.check_profile()
        self.assertEqual(r.validate_packet(self.raw, self.sha), self.packet)
        self.assertEqual(self.verify(), self.compiles)
        self.assertEqual(self.ui()["decisions"], 0)

    def test_changed_packet(self):
        self.assertRaises(ValueError, r.validate_packet, self.raw + b" ", self.sha)

    def test_rewrapped_foreign_blob_or_path(self):
        for prop, value in (("newOid", "3"*40), ("path", "../A.cs"), ("kind", "scene"),
                            ("binary", True), ("newLineCount", False)):
            p = copy.deepcopy(self.packet)
            p["diff"]["files"][0][prop] = value
            raw = json.dumps(p).encode()
            self.assertRaises(ValueError, r.validate_packet, raw, r.digest(raw))

    def test_span_cannot_rewrite_the_code(self):
        self.packet["diff"]["files"][0]["hunks"][0]["lines"][1]["spans"] = [
            dict(text="class Other {}", changed=True)]
        raw = json.dumps(self.packet).encode()
        self.assertRaises(ValueError, r.validate_packet, raw, r.digest(raw))

    def test_swapped_compiles(self):
        self.compiles.reverse()
        self.assertRaises(ValueError, self.verify)

    def test_reused_failed_log(self):
        self.compiles[0]["log"] = self.compiles[1]["log"]
        self.assertRaises(ValueError, self.verify)

    def test_wrong_core(self):
        self.export["producer"] = "9"*64
        self.assertRaises(ValueError, self.verify)

    def test_decision_contamination(self):
        self.assertRaises(ValueError, r.verify_producer, self.packet, self.sha,
                          self.producer() + b"\nMAGS_QUICK_COMPILE {}\n", "1"*64, "4"*64)

    def test_ui_forbids_decision_target_or_simulation(self):
        for key in ("target", "synthetic"):
            self.states[2][key] = True
            self.assertRaises(ValueError, self.ui)
            self.states[2][key] = False

    def test_damaged_shown_log(self):
        self.states[3]["painted"]["receipt-log"] = "1"*64
        self.assertRaises(ValueError, self.ui)

    def test_missing_held_callback(self):
        self.trace = [item for item in self.trace if item[0] != "MAGS_ARCHIVE_STALE"]
        self.assertRaises(ValueError, self.ui)

    def test_generation_or_index_confusion(self):
        self.states[1]["selected"] = False
        self.assertRaises(ValueError, self.ui)
        self.states[1]["selected"] = 0
        self.states[-1]["generation"] = 45
        self.assertRaises(ValueError, self.ui)

    def test_repeat_and_discard_are_rejected(self):
        self.trace.insert(3, self.trace[3])
        self.assertRaises(ValueError, self.ui)
        self.trace.pop(3)
        self.trace[3] = ("MAGS_ARCHIVE_CLICK", "rv-discard")
        self.assertRaises(ValueError, self.ui)

    def test_sealed_pair_is_private_and_bound(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            folder, run = root / "QuickReceipt", root / "QuickReceiptRun"
            for d in (run, folder):
                d.mkdir(mode=0o700)
            for file, data in [(run / "issued.json", json.dumps(dict(core="1"*64, seed="4"*64, test=r.TEST)).encode()),
                               (run / "exit", b"0\n"), (run / "verified.sha256", (self.sha + "\n").encode()),
                               (run / "verification.log", self.producer()), (folder / "receipt.json", self.raw)]:
                file.write_bytes(data)
                file.chmod(0o600)
            self.assertEqual(r.load_archive(folder, self.sha), (self.raw, self.packet))
            file.chmod(0o644)
            self.assertRaises(ValueError, r.load_archive, folder, self.sha)
            file.chmod(0o600)
            os.link(file, root / "copy")
            self.assertRaises(ValueError, r.load_archive, folder, self.sha)

    def test_bad_proof_aborts_before_app_launch(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(r.subprocess, "run") as launch:
            root = Path(tmp).resolve()
            fake = root / "binary"
            fake.write_text("fixture")
            fake.chmod(0o700)
            args = type("Args", (), dict(binary=fake, archive=root, digest=self.sha, out=root/"ignored"))
            with self.assertRaises((ValueError, FileNotFoundError)):
                r.replay(args)
            launch.assert_not_called()
            self.assertFalse(args.out.exists())


if __name__ == "__main__":
    unittest.main()
