"""Offline guard tests. The opaque input placeholders are never opened by Unity."""
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import time
import unittest

import check as fixture


class ActorFixtureGuards(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.lab = Path(scratch.name).resolve() / "Lab"
        for rel in fixture.INPUTS:
            file = self.lab / rel
            file.parent.mkdir(parents=True, exist_ok=True)
            if rel in fixture.PACKAGE:
                shutil.copyfile(fixture.BUNDLE / rel, file)
            elif rel == ".mags-timeline-issued":
                file.write_text(fixture.PLAN)
            else:
                file.write_bytes(b"opaque placeholder")
        self.pid = 5872

    def rejected(self):
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.lab)
        self.assertFalse((self.lab / fixture.RECORD).exists())

    def test_requires_both_markers_and_the_exact_bridge(self):
        for name in [".mags-disposable", ".mags-timeline-issued", *fixture.PACKAGE]:
            path = self.lab / name
            before = path.read_bytes()
            path.unlink()
            self.rejected()
            path.write_bytes(before)
        (self.lab / fixture.PACKAGE[0]).write_bytes(b"wrong version")
        self.rejected()

    def test_protects_existing_assets_metadata_and_real_worktrees(self):
        for name in (fixture.SCRIPT, fixture.SCRIPT + ".meta", fixture.FOLDER, fixture.FOLDER + ".meta",
                     ".git", "Temp/UnityLockfile", "Library/AgentBridge/heartbeat.json"):
            path = self.lab / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(b"keep")
            self.rejected()
            self.assertEqual(path.read_bytes(), b"keep")
            path.unlink()

    def test_refuses_a_linked_input_output_or_project(self):
        original = self.lab / fixture.TIMELINE
        other = self.lab.parent / "other"
        original.rename(other)
        original.symlink_to(other)
        self.rejected()
        original.unlink()
        other.rename(original)
        (self.lab / fixture.FOLDER).symlink_to("missing")
        self.rejected()
        link = self.lab.parent / "copy" / "Lab"
        link.parent.mkdir()
        link.symlink_to(self.lab, target_is_directory=True)
        with self.assertRaises(RuntimeError):
            fixture.prepare(link)

    def test_no_reinstall_or_fake_pass_after_interruption(self):
        token = fixture.prepare(self.lab)
        record = self.lab / fixture.RECORD
        self.assertEqual(json.loads((record / "prepared.json").read_text())["ticket"], token)
        self.assertEqual((self.lab / fixture.SCRIPT).read_bytes(), (fixture.HERE / "MagsActorFixture.cs").read_bytes())
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.lab)
        (record / "issued").write_text(token)
        with self.assertRaises(RuntimeError):
            fixture.verify(self.lab, self.pid)

    def sample(self, blends=False):
        token = fixture.prepare(self.lab, blends)
        record = self.lab / fixture.RECORD
        (record / "issued").write_text(token)
        (self.lab / fixture.FOLDER).mkdir()
        for name in (fixture.FOLDER, fixture.SCENE, fixture.CONTROLLER):
            (self.lab / (name + ".meta")).touch()
        for name in (fixture.SCENE, fixture.CONTROLLER):
            (self.lab / name).write_bytes(b"simulated " + name.encode())
        ready = dict(ticket=token, pid=self.pid, blends=blends, scene=fixture.SCENE, target=fixture.TARGET,
                     controller=fixture.CONTROLLER, clean=True, sceneHash=fixture.digest(self.lab / fixture.SCENE),
                     controllerHash=fixture.digest(self.lab / fixture.CONTROLLER))
        (record / "ready.json").write_text(json.dumps(ready))
        hb = self.lab / "Library/AgentBridge/heartbeat.json"
        hb.parent.mkdir(parents=True)
        hb.write_text(json.dumps(dict(protocol=1, pid=self.pid, unityVersion="6000.5.10f1",
                                     projectPath=str(self.lab), utcMs=time.time_ns() // 1_000_000,
                                     isPlaying=False, isCompiling=False, isUpdating=False, busyJobId=None)))
        return hb

    def test_optional_blend_mode_requires_saved_confirmation_matching_preparation(self):
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.lab, 1)
        self.sample(True)
        self.assertIs(fixture.verify(self.lab, self.pid)["blends"], True)
        path = self.lab / fixture.RECORD / "ready.json"
        result = json.loads(path.read_text())
        for bad in [None, False, 1, "true"]:
            path.write_text(json.dumps({**result, "blends": bad}))
            with self.assertRaises(RuntimeError):
                fixture.verify(self.lab, self.pid)

    def test_verification_only_reads_and_checks_identity_and_receipt(self):
        heartbeat = self.sample()
        before = {p: p.read_bytes() for p in self.lab.rglob("*") if p.is_file()}
        result = fixture.verify(self.lab, self.pid)
        self.assertEqual(result["request"], dict(target="Pier/Beacon", scenePath="Assets/MagsActorFixture/Beacon.unity"))
        self.assertEqual(before, {p: p.read_bytes() for p in self.lab.rglob("*") if p.is_file()})
        for rel in (fixture.SCENE, fixture.CONTROLLER, fixture.NORTH, fixture.TIMELINE,
                    fixture.SCRIPT, fixture.RECORD + "/issued"):
            path = self.lab / rel
            path.write_bytes(b"tampered")
            with self.assertRaises(RuntimeError):
                fixture.verify(self.lab, self.pid)
            path.write_bytes(before[path])
        original = json.loads(before[heartbeat])
        for key, wrong in (("pid", self.pid + 1), ("projectPath", str(self.lab.parent)), ("busyJobId", "job"),
                           ("isPlaying", True), ("isCompiling", True), ("utcMs", 1)):
            heartbeat.write_text(json.dumps({**original, key: wrong}))
            with self.assertRaises(RuntimeError):
                fixture.verify(self.lab, self.pid)


if __name__ == "__main__":
    unittest.main()
