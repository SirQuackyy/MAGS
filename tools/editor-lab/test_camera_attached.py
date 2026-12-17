"""Offline checks only. Opaque scratch files, no Unity process or UI."""
import io
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import time
import unittest
import wave
from unittest.mock import patch

import camera_attached as driver
from storyboard.actor_fixture import check as actor
from storyboard.camera_fixture import check as fixture
from storyboard.camera_fixture import close as shutdown


class CameraFixture(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve() / "Lab"
        for rel in (*actor.INPUTS, *fixture.PACKAGE):
            path = self.root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            if rel in (*actor.PACKAGE, *fixture.PACKAGE):
                shutil.copyfile(actor.BUNDLE / rel, path)
            elif rel == ".mags-disposable":
                path.touch()
            elif rel == ".mags-timeline-issued":
                path.write_text(actor.PLAN)
            else:
                path.write_bytes(b"original")

    def test_cue_manifest_requires_the_correct_seeded_voice_and_pinned_bridge(self):
        reply = self.root/"Assets/MagsPierCues/Reply.wav"
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.root, cue=True)
        self.assertFalse((self.root/fixture.RECORD).exists())
        with wave.open(str(reply), "wb") as wav:
            wav.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
            wav.writeframes(bytes(72000))
        token = fixture.prepare(self.root, cue=True)
        record = self.root / fixture.RECORD
        intent = json.loads((record/"prepared.json").read_text())
        self.assertTrue(intent["cue"])
        self.assertEqual(intent["ticket"], token)
        self.assertEqual((self.root/fixture.DOCUMENT).read_bytes(), fixture.CUE_SOURCE)
        self.assertEqual((record/"request.json").read_text(), fixture.request(True))
        plan = json.loads(fixture.request(True))
        self.assertEqual(plan["plan"]["audio"][0]["time"], 0.3)
        self.assertEqual(plan["plan"]["signals"][0]["name"], "Line.reply")
        code = (self.root/fixture.INSTALL).read_text()
        for value in (plan["planSha256"], actor.encoded_hash(fixture.request(True))):
            self.assertIn(value, code)
        with self.assertRaises(RuntimeError):
            fixture.verify(self.root, 87, cue=False)

    def test_paired_voice_requires_the_precise_lab_mode(self):
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.root, cue_pair=True)
        with wave.open(str(self.root/"Assets/MagsPierCues/Reply.wav"), "wb") as wav:
            wav.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
            wav.writeframes(bytes(72000))
        fixture.prepare(self.root, cue=True, cue_pair=True)
        intent = json.loads((self.root/fixture.RECORD/"prepared.json").read_text())
        self.assertTrue(intent["cue"] and intent["cuePair"])
        self.assertEqual((self.root/fixture.DOCUMENT).read_bytes(), fixture.CUE_SOURCE)
        with self.assertRaises(RuntimeError):
            fixture.verify(self.root, 87, cue=True)

    def test_curve_fixture_binds_a_moving_shot_without_reusing_the_xyz_ticket(self):
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.root, cue=True, curve=True)
        self.assertFalse((self.root/fixture.RECORD).exists())
        ticket = fixture.prepare(self.root, curve=True)
        record = self.root / fixture.RECORD
        intent = json.loads((record/"prepared.json").read_text())
        self.assertTrue(intent["curve"] and not intent["cue"])
        self.assertEqual(ticket, intent["ticket"])
        self.assertEqual((self.root/fixture.DOCUMENT).read_bytes(), fixture.CURVE_SOURCE)
        self.assertEqual((record/"request.json").read_text(), fixture.request(curve=True))
        plan = json.loads(fixture.request(curve=True))
        self.assertEqual(plan["plan"]["shots"][0]["camera"]["keys"], driver.keys(3))
        self.assertNotEqual(plan["planSha256"], json.loads(fixture.request())["planSha256"])
        code = (self.root/fixture.INSTALL).read_text()
        for token in (plan["planSha256"], actor.encoded_hash(fixture.request(curve=True))):
            self.assertIn(token, code)
        self.assertEqual(driver.CURVE_SAVED.replace(b'camera_interpolation = "hold"\n',b''), fixture.CURVE_SOURCE)
        with self.assertRaises(RuntimeError):
            fixture.verify(self.root, 87)

    def test_independent_parts_require_the_animation_ticket_and_the_original_script(self):
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.root, motion_parts=True)
        record = self.root / fixture.RECORD
        self.assertFalse(record.exists())
        fixture.prepare(self.root, motion=True, motion_parts=True)
        intent = json.loads((record/"prepared.json").read_text())
        self.assertTrue(intent["motionParts"] and intent["motion"])
        self.assertEqual((self.root/fixture.DOCUMENT).read_bytes(), fixture.MOTION_SOURCE)
        self.assertEqual((record/"request.json").read_text(), fixture.request(motion=True))
        with self.assertRaisesRegex(RuntimeError, "Camera source or ticket changed"):
            fixture.verify(self.root, 87, motion=True)

    def test_motion_manifest_refuses_existing_animation_and_hashes_the_exact_actor_and_motion(self):
        for name in (fixture.ANIMATION, fixture.ANIMATION+".meta"):
            existing = self.root / name
            existing.write_bytes(b"artist")
            with self.assertRaises(RuntimeError):
                fixture.prepare(self.root, motion=True)
            self.assertEqual(existing.read_bytes(), b"artist")
            self.assertFalse((self.root/fixture.RECORD).exists())
            existing.unlink()
        ticket = fixture.prepare(self.root, motion=True)
        record = self.root / fixture.RECORD
        intent = json.loads((record/"prepared.json").read_text())
        self.assertEqual(intent["ticket"], ticket)
        self.assertTrue(intent["motion"] and not intent["curve"] and not intent["cue"])
        self.assertEqual((self.root/fixture.DOCUMENT).read_bytes(), fixture.MOTION_SOURCE)
        request = (record/"request.json").read_text()
        self.assertEqual(request, fixture.request(motion=True))
        plan = json.loads(request)
        self.assertEqual(plan["plan"]["animations"], [driver.expected_motion("motion",None,None)["motion"]])
        code = (self.root/fixture.INSTALL).read_text()
        for token in (plan["planSha256"], actor.encoded_hash(request)):
            self.assertIn(token, code)
        self.assertIn(b"at = 0.40000001, duration = 0.75 }] # keep my notes", driver.MOTION_SAVED)

    def test_closed_independent_clone_and_exclusive_destinations(self):
        for rel in [".git", "Temp/UnityLockfile", fixture.DOCUMENT, fixture.RECORD, fixture.SCENE,
                    fixture.FOLDER, fixture.FOLDER + ".meta", fixture.INSTALL, fixture.INSTALL + ".meta"]:
            path = self.root / rel
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_text("keep")
            with self.assertRaises(RuntimeError):
                fixture.prepare(self.root)
            self.assertEqual(path.read_text(), "keep")
            path.unlink()
        (self.root/fixture.FOLDER).symlink_to(self.root.parent)
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.root)
        self.assertFalse((self.root/fixture.RECORD).exists())

    def lease(self):
        token = fixture.prepare(self.root)
        work = self.root / fixture.RECORD
        (work/"issued").write_text(token)
        lease = dict(pid=87, ticket=token, nonce="a"*32, dirty=False, recoverySha256="")
        (work/"lease.json").write_text(json.dumps(lease))
        heartbeat = self.root/"Library/AgentBridge/heartbeat.json"
        heartbeat.parent.mkdir(parents=True)
        heartbeat.write_text(json.dumps(dict(pid=87,protocol=1,unityVersion="6000.5.10f1",projectPath=str(self.root),
                                             utcMs=time.time_ns() // 1_000_000, isCompiling=False,
                                             isPlaying=False,isUpdating=False,busyJobId=None)))
        return work, lease, heartbeat

    def test_close_refuses_changed_pid_busy_session_and_unconfirmed_prior_request(self):
        work, lease, heartbeat = self.lease()
        with self.assertRaises(RuntimeError):
            shutdown.close(self.root, 88)
        state = json.loads(heartbeat.read_text())
        for field, value in (("isPlaying", True), ("busyJobId","import"), ("pid",88),
                             ("projectPath",str(self.root.parent)),("utcMs",0)):
            heartbeat.write_text(json.dumps(dict(state, **{field:value})))
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                shutdown.close(self.root, 87)
            self.assertFalse((work/"close").exists())
        heartbeat.write_text(json.dumps(state))
        (work/"close").write_text("already requested")
        with self.assertRaises(RuntimeError):
            shutdown.close(self.root, 87)
        self.assertEqual((work/"close").read_text(), "already requested")

    def test_dirty_close_requires_matching_backup_hash_and_observed_exit(self):
        work, lease, _ = self.lease()
        recovery = self.root / ("Assets/MagsCameraRecovery_" + lease["ticket"] + ".unity")
        def acknowledge(_):
            self.assertEqual((work/"close").read_text(), lease["ticket"] + ":" + lease["nonce"])
            recovery.write_bytes(b"synthetic recovery receipt")
            (work/"closing.json").write_text(json.dumps(dict(
                lease,dirty=True,recoverySha256=fixture.digest(recovery))))
        with patch.object(shutdown.time,"sleep",side_effect=acknowledge), patch.object(
                shutdown,"gone",return_value=True) as gone:
            observed = shutdown.close(self.root,87)
            gone.assert_called_once_with(87)
            self.assertTrue(observed["recoveredDirtyScene"])
            self.assertEqual(observed["recoverySha256"],fixture.digest(recovery))
        self.assertEqual(json.loads((work/"closed.json").read_text()), observed)
        with self.assertRaises(RuntimeError):
            shutdown.close(self.root,87)

    def test_close_cannot_succeed_with_missing_heartbeat_or_editor_still_alive(self):
        work, lease, heartbeat = self.lease()
        data = heartbeat.read_bytes()
        heartbeat.unlink()
        with self.assertRaises((OSError, RuntimeError)):
            shutdown.close(self.root, 87)
        heartbeat.write_bytes(data)
        with patch.object(shutdown.time,"monotonic",side_effect=[0,1,60]), patch.object(
                shutdown.time,"sleep",return_value=None), patch.object(shutdown,"gone",return_value=False):
            with self.assertRaisesRegex(RuntimeError,"unconfirmed"):
                shutdown.close(self.root,87)
        self.assertTrue((work/"close").is_file())
        self.assertFalse((work/"closed.json").exists())

    def delayed(self, dirty=False):
        work, lease, heartbeat = self.lease()
        heartbeat.unlink()
        (work/"close").write_bytes((lease["ticket"] + ":" + lease["nonce"]).encode())
        if dirty:
            recovery = self.root / ("Assets/MagsCameraRecovery_" + lease["ticket"] + ".unity")
            recovery.write_bytes(b"verified copy")
            lease.update(dirty=True, recoverySha256=fixture.digest(recovery))
        (work/"closing.json").write_text(json.dumps(lease))
        return work, lease

    def test_reconcile_confirms_late_exit_without_heartbeat_dispatch_or_receipt_writes(self):
        work, lease = self.delayed()
        def snapshot():
            return {p:(p.stat().st_mtime_ns,p.read_bytes()) for p in self.root.rglob("*") if p.is_file()}
        before = snapshot()
        with patch.object(shutdown, "gone",return_value=True) as exit_probe, patch.object(
                shutdown,"authorize",side_effect=AssertionError), patch.object(
                shutdown.os,"link",side_effect=AssertionError):
            result = shutdown.reconcile(self.root,87)
            self.assertTrue(result["reconciled"] and result["exited"] and result["lockReleased"])
            self.assertFalse(result["recoveredDirtyScene"])
            exit_probe.assert_called_once_with(87)
            self.assertEqual(result,shutdown.reconcile(self.root,87))
        self.assertEqual(before,snapshot())
        self.assertFalse((work/"closed.json").exists())

    def test_reconcile_rejects_live_editor_lock_or_unverified_recovery(self):
        work, lease = self.delayed(dirty=True)
        with patch.object(shutdown, "gone",return_value=False), self.assertRaises(RuntimeError):
            shutdown.reconcile(self.root,87)
        lock = self.root/"Temp/UnityLockfile"
        lock.parent.mkdir()
        lock.touch()
        with patch.object(shutdown, "gone",return_value=True):
            with self.assertRaises(RuntimeError):
                shutdown.reconcile(self.root,87)
            lock.unlink()
            self.assertEqual(shutdown.reconcile(self.root,87)["recoverySha256"],lease["recoverySha256"])
            recovery = self.root / ("Assets/MagsCameraRecovery_" + lease["ticket"] + ".unity")
            recovery.write_bytes(b"changed")
            with self.assertRaises(RuntimeError):
                shutdown.reconcile(self.root,87)
            recovery.unlink()
            with self.assertRaises(RuntimeError):
                shutdown.reconcile(self.root,87)
        self.assertFalse((work/"closed.json").exists())

    def test_reconcile_requires_the_exact_original_inputs_request_pid_and_acknowledgement(self):
        work, lease = self.delayed()
        with patch.object(shutdown,"gone",return_value=True):
            with self.assertRaises(RuntimeError):
                shutdown.reconcile(self.root,88)
            for path in (work/"close",work/"issued",work/"request.json",self.root/fixture.INSTALL,
                         self.root/actor.NORTH):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.subTest(path=path), self.assertRaises(RuntimeError):
                    shutdown.reconcile(self.root,87)
                path.write_bytes(original)
            for field,value in (("ticket","c"*32), ("nonce","d"*32), ("pid",88),
                                ("dirty",0), ("recoverySha256","0"*64)):
                (work/"closing.json").write_text(json.dumps(dict(lease,**{field:value})))
                with self.subTest(field=field), self.assertRaises(RuntimeError):
                    shutdown.reconcile(self.root,87)
            (work/"closing.json").write_text(json.dumps(lease))
            (work/"closed.json").write_text("{}")
            with self.assertRaises(RuntimeError):
                shutdown.reconcile(self.root,87)
            self.assertEqual((work/"closed.json").read_text(),"{}")
            (work/"closed.json").unlink()
            (work/"close").unlink()
            with self.assertRaises(RuntimeError):
                shutdown.reconcile(self.root,87)
            self.assertFalse((work/"close").exists())

    def test_plan_and_ticket_are_bound_to_the_fixture_and_editor(self):
        ticket = fixture.prepare(self.root)
        with self.assertRaises(RuntimeError):
            fixture.prepare(self.root)
        record = self.root / fixture.RECORD
        plan = json.loads(fixture.request())["planSha256"]
        code = (self.root/fixture.INSTALL).read_text()
        for token in (plan, actor.encoded_hash(fixture.request())):
            self.assertIn(token,code)
        (record/"issued").write_text(ticket)
        for rel in (fixture.SCENE,fixture.TIMELINE,fixture.TIMELINE + ".meta"):
            path = self.root/rel
            path.parent.mkdir(exist_ok=True, parents=True)
            path.write_text("built")
        heartbeat = self.root/"Library/AgentBridge/heartbeat.json"
        heartbeat.parent.mkdir(parents=True)
        heartbeat.write_text(json.dumps(dict(pid=87,protocol=1,unityVersion="6000.5.10f1",projectPath=str(self.root),
                                              utcMs=time.time_ns() // 1_000_000, isCompiling=False,
                                              isPlaying=False,isUpdating=False,busyJobId=None)))
        digest = fixture.digest(self.root/fixture.TIMELINE)
        result = dict(ticket=ticket, pid=87, plan=plan, sceneHash=digest,timelineHash=digest,timelineMeta=digest,
                      firstX=1,clean=True,artistTrack=True)
        (record/"ready.json").write_text(json.dumps(result))
        self.assertEqual(fixture.verify(self.root,87), result)
        with self.assertRaises(RuntimeError):
            fixture.verify(self.root,88)
        (record/"advance").write_text(ticket)
        result.update(firstX=3)
        (record/"changed.json").write_text(json.dumps(result))
        with self.assertRaises(RuntimeError):
            fixture.verify(self.root,87,True)
        (self.root/fixture.TIMELINE).write_text("adjusted")
        result.update(timelineHash=fixture.digest(self.root/fixture.TIMELINE))
        (record/"changed.json").write_text(json.dumps(result))
        self.assertEqual(fixture.verify(self.root,87,True), result)
        (self.root/fixture.TIMELINE).write_text("drift")
        with self.assertRaises(RuntimeError):
            fixture.verify(self.root,87,True)


class CameraTrace(unittest.TestCase):
    @staticmethod
    def trace(cue=False, curve=False, motion=False, motion_parts=False, cue_pair=False):
        lines = ["untrusted /secret/place"]
        for step, action in (driver.PAIR_STEPS if cue_pair else driver.MOTION_PART_STEPS if motion_parts else driver.CUE_STEPS if cue else driver.CURVE_STEPS if curve else driver.MOTION_STEPS if motion else driver.STEPS):
            hit = dict(step=step, key=action) if isinstance(action,str) else dict(
                step=step, slot=action, x=50, y=40, viewport=[0,0,100,80])
            lines.append("MAGS_CAMERA_READ_INPUT " + json.dumps(hit))
            lines.append("MAGS_CAMERA_READ_STATE " + json.dumps((driver.expected_pair if cue_pair else driver.expected_motion_parts if motion_parts else driver.expected_cue if cue else driver.expected_curve if curve else driver.expected_motion if motion else driver.expected)(step, "a"*64, "b"*64)))
        return "\n".join([*lines, "MAGS_CAMERA_READ_DONE", ""])

    def run_trace(self, trace, early=False, cue=False, curve=False, motion=False, motion_parts=False, cue_pair=False):
        advanced = []
        saved = []
        log = io.StringIO()
        def stream():
            for row in trace.splitlines():
                if 'READ_INPUT {"step": "reject"' in row:
                    self.assertEqual(advanced,[True])
                if 'READ_INPUT {"step": "save"' in row:
                    saved.append(True)
                yield row
        def advance():
            self.assertFalse(saved)
            self.assertIn('"step": "blocked-save"', log.getvalue())
            advanced.append(True)
        before, after = driver.documents(cue, curve, motion)
        result = driver.verify(stream(), log, advance, lambda:after if early or saved else before, cue=cue, curve=curve, motion=motion, motion_parts=motion_parts, cue_pair=cue_pair)
        self.assertNotIn("secret",log.getvalue())
        self.assertEqual(saved,[True])
        return result

    def test_pair_must_decline_an_unresolved_choice_recheck_both_lanes_and_save_only_once(self):
        options = dict(cue=True, cue_pair=True)
        trace = self.trace(**options)
        result = self.run_trace(trace, **options)
        self.assertEqual((result["observations"], result["clicks"], result["observedSaves"]), (19, 15, 1))
        for step, field, replacement in [
                ("compare", "preview", .475), ("unresolved", "undo", 1), ("line-before", "preview", .625),
                ("reject", "stale", False), ("refresh", "witness", [.475, .625]),
                ("voice-after", "preview", .475), ("line-after", "preview", .875),
                ("choose-voice", "preview", .475), ("undo", "voice", .475),
                ("redo", "witness", [.3,.875]), ("save", "line", .475)]:
            with self.subTest(step=step), self.assertRaises(driver.Refusal):
                rows = trace.splitlines()
                for i, row in enumerate(rows):
                    if not row.startswith("MAGS_CAMERA_READ_STATE "):
                        continue
                    data = json.loads(row.split(" ",1)[1])
                    if data["step"] == step:
                        data[field] = replacement
                        rows[i] = "MAGS_CAMERA_READ_STATE " + json.dumps(data)
                self.run_trace("\n".join(rows), **options)
        with self.assertRaises(driver.Refusal):
            self.run_trace(self.trace(cue=True), **options)
        with self.assertRaises(driver.Refusal):
            self.run_trace(trace, early=True, **options)

    def test_cue_trace_requires_both_lanes_real_controls_and_one_verified_save(self):
        trace = self.trace(cue=True)
        result = self.run_trace(trace, cue=True)
        self.assertEqual((result["observations"],result["clicks"],result["observedSaves"]), (14,10,1))
        for old,new in [
            ('"slot": 30', '"slot": 8'), ('"slot": 27', '"slot": 26'), ('"selected": "reply"', '"selected": null'),
            ('"voice": 0.875','"voice": 0.3'), ('"line": 0.875','"line": 0.3'),
            ('"clip": 0.625','"clip": 0.875'), ('"marker": 0.3','"marker": 0.875'),
            ('"start": 0.875','"start": 0.625'), ('"offset": 0.875','"offset": 0.625'),
            ('"stale": true','"stale": false'), ('"undo": 1','"undo": 2'),
            ('"redo": 1','"redo": 0'), ('"b' + 'b'*63 + '"', '"'+ 'a'*64 + '"'),
        ]:
            with self.subTest(old=old), self.assertRaises(driver.Refusal):
                self.run_trace(trace.replace(old,new,1),cue=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(trace, early=True, cue=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(self.trace(), cue=True)

    def test_curve_trace_gates_equal_xyz_real_preview_and_stale_curve(self):
        trace = self.trace(curve=True)
        result = self.run_trace(trace, curve=True)
        self.assertEqual((result["observations"],result["clicks"],result["observedSaves"]), (12,8,1))
        for old, new in [
            ('"reviewMode": "linear"', '"reviewMode": "auto"'),
            ('"proofMode": "hold"', '"proofMode": "linear"'),
            ('"draftMode": "hold"', '"draftMode": "auto"'),
            ('"planMode": "hold"', '"planMode": "linear"'),
            ('"midpoint": [3.0, 3.0, 10.0]', '"midpoint": [2.5, 3.5, 10.5]'),
            ('"keyChanges": 0', '"keyChanges": 1'), ('"stale": true', '"stale": false'),
            ('"redo": 1', '"redo": 0'), ('"undo": 1', '"undo": 2'),
            ('3.0, 3.0, 10.0', '1.0, 3.0, 10.0'), ("b"*64, "a"*64),
        ]:
            self.assertIn(old, trace)
            with self.subTest(old=old), self.assertRaises(driver.Refusal):
                self.run_trace(trace.replace(old, new, 1),curve=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(trace, early=True, curve=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(self.trace(), curve=True)

    def test_motion_parts_runner_passes_the_same_variant_to_the_child_and_trace_verifier(self):
        # All launch, ticket, heartbeat and replay interfaces are mocked.
        with TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            lab = root / "Lab"
            lab.mkdir()
            binary = root / "mock"
            binary.write_bytes(b"\xcf\xfa\xed\xfe MAGS_CAMERA_READ_DONE MAGS_CAMERA_READ_BLOCKED "
                               b"MAGS_CAMERA_READ_PID MAGS_CAMERA_READ_STATE story-camera-read "
                               b"MAGS_CAMERA_READ_MOTION readDuration MAGS_CAMERA_READ_MOTION_PARTS start-before")
            with (patch.object(driver.sys, "platform", "darwin"), patch.object(driver.os, "access", return_value=True),
                  patch.object(driver, "fingerprint", return_value={}),
                  patch.object(fixture, "verify", return_value={"ticket":"mock"}) as check,
                  patch.object(fixture, "fresh"), patch.object(driver.threading, "Timer"),
                  patch.object(driver.subprocess, "Popen") as child,
                  patch.object(driver, "verify", side_effect=driver.Refusal("stop at the trace")) as verify):
                with self.assertRaisesRegex(driver.Refusal, "stop at the trace"):
                    driver.run(lab, 99, binary, root/"Result", 4, motion_parts=True)
                options = dict(cue=False, curve=False, motion=True, motion_parts=True)
                self.assertEqual(check.call_args.kwargs, options)
                self.assertEqual(verify.call_args.kwargs, options)
                for key in ("MAGS_CAMERA_READ_MOTION", "MAGS_CAMERA_READ_MOTION_PARTS"):
                    self.assertEqual(child.call_args.kwargs["env"][key], "1")

    def test_partial_motion_requires_visible_edges_preserved_offset_and_both_raw_revisions(self):
        options = dict(motion=True, motion_parts=True)
        trace = self.trace(**options)
        result = self.run_trace(trace, **options)
        self.assertEqual((result["observations"], result["clicks"], result["observedSaves"]), (20, 16, 1))
        for old, new in [
            ('"preview": [0.625, 0.6]', '"preview": [0.625, 0.825]'),
            ('"preview": [0.625, 0.75]', '"preview": [0.40000001, 0.75]'),
            ('"preview": [0.40000001, 0.75]', '"preview": [0.4, 0.75]'),
            ('"verifiedStart": 0.625', '"verifiedStart": 0.4'),
            ('"step": "length-only", "slot": 3', '"step": "length-only", "slot": 2'),
            ('"stale": true', '"stale": false'), ('"verifiedLength": 0.825', '"verifiedLength": 0.75'),
            ('"draft": [0.40000001, 0.75]', '"draft": [0.625, 0.75]'), ('"undo": 1', '"undo": 2'),
        ]:
            self.assertIn(old, trace)
            with self.assertRaises(driver.Refusal):
                self.run_trace(trace.replace(old, new, 1), **options)
        with self.assertRaises(driver.Refusal):
            self.run_trace(self.trace(motion=True), **options)
        with self.assertRaises(driver.Refusal):
            self.run_trace(trace, motion=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(trace, early=True, **options)

    def test_motion_replay_checks_true_length_mode_draft_precise_start_and_asset_identity(self):
        trace = self.trace(motion=True)
        result = self.run_trace(trace, motion=True)
        self.assertEqual((result["observations"],result["clicks"],result["observedSaves"]), (16,12,1))
        for old, new in [
            ('"lengthMode": true', '"lengthMode": false'), ('"slot": 31', '"slot": 30'),
            ('"duration": 0.825', '"duration": 0.75'), ('"verifiedLength": 0.75', '"verifiedLength": 0.825'),
            ('"offset": 0.40000001', '"offset": 0.4'), ('"time": 0.4', '"time": 0.3'),
            ('"stale": true', '"stale": false'), ('"redo": 1', '"redo": 0'), ('"undo": 1', '"undo": 2'),
            ('"target": "Lantern"', '"target": "Camera"'), ("MagsCameraAction.anim", "Other.anim"),
            ("b"*64, "a"*64), ('"draft": [0.40000001, 0.75]', '"draft": [0.40000001, 0.6]'),
        ]:
            self.assertIn(old, trace)
            with self.subTest(old=old), self.assertRaises(driver.Refusal):
                self.run_trace(trace.replace(old, new, 1),motion=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(trace, early=True, motion=True)
        with self.assertRaises(driver.Refusal):
            self.run_trace(self.trace(cue=True), motion=True)

    def test_thirteen_states_one_import_and_no_save_in_comparison(self):
        result = self.run_trace(self.trace())
        self.assertEqual((result["observations"], result["clicks"], result["observedSaves"]), (13,9,1))
        self.assertTrue(result["staleRefused"])

    def test_refuses_stale_receipts_changed_poses_and_fabricated_success(self):
        for old, new in [
            ('"x": 50', '"x": 1'), ('"x": 50', '"x": true'), ('"x": 50', '"x": NaN'),
            ('"selected": 1', '"selected": 0'), ('"stale": true','"stale": false'),
            ('"redo": 1', '"redo": 0'), ('"undo": 1', '"undo": 2'), ('"step": "next"', '"step": "redo"'),
            ('"key": "ctrl-s"', '"key": "ctrl-z"'), ("b"*64, "a"*64),
            ('3.0, 3.0, 10.0','1.0, 3.0, 10.0'), ('"disk": "saved"', '"disk": "original"'),
            ("MAGS_CAMERA_READ_DONE", ""), ("MAGS_CAMERA_READ_DONE","MAGS_CAMERA_READ_DONE\nMAGS_EXTRA"),
        ]:
            with self.subTest(old=old), self.assertRaises(driver.Refusal):
                self.run_trace(self.trace().replace(old,new,1))
        with self.assertRaises(driver.Refusal):
            self.run_trace(self.trace(),early=True)


if __name__ == "__main__":
    unittest.main()
