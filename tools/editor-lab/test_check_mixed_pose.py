"""Offline synthetic records only. No attached Editor, app or network."""
import json
import math
from pathlib import Path
import tempfile
import time
import unittest

import check_mixed_pose as proof
from fly import check


def simulated(*, start=100000, bad="", coalesce=True, compact=False):
    lines = ["MAGS_CAMERA stream=0 connected", "MAGS_RESOLUTION 0 " + ("960 540" if compact else "1280 720")]
    history, ack, tick = [], 0, 0
    x, y, z = 0., 2., 7.
    yaw, pitch = math.radians(358), math.radians(8)
    axes = None

    def capture():
        nonlocal tick
        tick += 1
        t = start+tick*50
        sign = -1 if tick % 2 else 1  # Both quaternion signs are valid.
        a, b = yaw/2, pitch/2
        q = [math.sin(b)*math.cos(a), math.sin(a)*math.cos(b),
             -math.sin(a)*math.sin(b), math.cos(a)*math.cos(b)]
        history.append(dict(utcMs=t, observedMs=t+7, elapsedMs=t-start, seq=tick, tick=tick,
                            session=1, p=[x,y,z], q=[sign*v for v in q], ack=ack, dirty=False, orthographic=False))
        lines.extend([f"MAGS_PIXELS 0 {tick} {ack} {tick+200}", f"MAGS_RX scene {tick} {t} {t+4} 12 0",
                      f"MAGS_FRAME {tick} 13 {t+13}"])

    capture()
    for step in proof.STEPS:
        lines.append("MAGS_FLY_GUARD " + json.dumps(dict(step=step, stream=0, tool=3, axes=axes,
                                                         seq=tick, ack=ack, text=False)))
        if step == "finish":
            break
        if step == "rmb":
            axes = 0
        elif step == "mouse-up":
            axes = None
        elif step[-1] in "wasd" and not step.startswith("look-"):
            key = step[-1]
            bit = 1 << "wasd".index(key)
            down = len(step) == 1
            axes = (axes | bit) if down else (axes & ~bit)
            lines.append(f"MAGS_FLY {key} {str(down).lower()} {axes} false")
        for j in range(6):
            if axes:
                mixed = step.startswith("look-") and j == 0
                corrupt = mixed and axes == 12
                t = start+tick*50
                stamp = t+17
                lines.append(f"MAGS_MOTION Look 0 {stamp}")
                if mixed:
                    d = (1 if step == "look-ne" else -1)*(1 if tick < 20 else 2)
                    lines.append(f"MAGS_FLY_PACKET 0 {stamp} Look {axes} {9*d/512} {8*d/512}")
                    if coalesce:
                        stamp += 13
                        lines.append(f"MAGS_MOTION Look 0 {stamp}")
                    if not (corrupt and bad == "no-turn"):
                        yaw += math.radians(240*9*d/512) * (-1 if corrupt and bad == "yaw" else 1)
                        pitch -= math.radians(140*8*d/512) * (-1 if corrupt and bad == "pitch" else 1)
                distance = 4*min((stamp-ack)/1000, .05)
                ack = stamp
                dx, dz = {1:(0,1), 9:(1,1), 8:(1,0), 12:(1,-1), 4:(0,-1),
                          6:(-1,-1), 2:(-1,0), 3:(-1,1)}[axes]
                if corrupt:
                    if bad == "axis":
                        dx, dz = dz, dx
                    if bad == "no-travel":
                        distance = 0.
                    if bad == "boost":
                        distance *= 3
                    if bad == "diagonal":
                        distance *= math.sqrt(2)
                heading = yaw
                if corrupt and bad == "old-basis":
                    heading -= math.radians(240*9*d/512)
                speed = distance / math.hypot(dx,dz)
                x += speed * (dx*math.cos(heading) + dz*math.sin(heading)*math.cos(pitch))
                y -= speed * dz*math.sin(pitch)
                z += speed * (-dx*math.sin(heading) + dz*math.cos(heading)*math.cos(pitch))
            capture()
    return "\n".join([*lines, "MAGS_FLY_GUARD_DONE"]), history


def rows(history):
    return [(json.dumps(p)+"\n").encode() for p in history]


class Mixed(unittest.TestCase):
    def test_quantized_local_motion_and_turns_even_when_zero_look_ticks_coalesce(self):
        for mixed in (True, False):
            text, history = simulated(coalesce=mixed, compact=mixed)
            result = proof.correlate(text, rows(history))
            self.assertEqual(result["simultaneous"], 9)
            self.assertEqual([p["mask"] for p in result["turns"]], [1,9,8,12,4,6,2,3,1])
            self.assertTrue(all(p["coalesced"] == mixed for p in result["turns"]))

    def test_wrong_turn_heading_speed_and_separate_motion_are_rejected(self):
        for fault in ("yaw", "pitch", "axis", "old-basis", "no-turn", "no-travel", "boost", "diagonal"):
            with self.subTest(fault=fault), self.assertRaisesRegex(RuntimeError, "mask 12"):
                text, history = simulated(bad=fault)
                proof.correlate(text, rows(history))

    def test_missing_reordered_changed_or_delayed_poses(self):
        text, history = simulated()
        for field, value in (("session",2), ("seq",60), ("tick",41), ("ack",99),
                             ("dirty",True), ("orthographic",True), ("q",[0,0,0,0]),
                             ("p",[0,float("nan"),0]), ("utcMs",101111), ("observedMs",1)):
            changed = history.copy()
            changed[32] = dict(history[32], **{field:value})
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                proof.correlate(text, rows(changed))
        for incoming in (history[1:], history[:-1], history[:20]+history[21:],
                         history[:32]+history[31:], history[:30]+list(reversed(history[30:33]))+history[33:]):
            with self.assertRaises(RuntimeError):
                proof.correlate(text, rows(incoming))
        history[-1]["p"][2] += .1
        with self.assertRaisesRegex(RuntimeError, "without acknowledgement"):
            proof.correlate(text, rows(history))

    def test_packet_timestamp_must_cross_at_the_turn_and_a_fresh_response_must_paint(self):
        text, history = simulated()
        # All of these records still include changing pixels and later ACKs.
        packet = next(line for line in text.splitlines() if line.startswith("MAGS_FLY_PACKET "))
        old = int(packet.split()[2])
        self.assertIn(f"MAGS_MOTION Look 0 {old+50}", text)
        for old_text, new_text in (
                (packet, packet.replace(str(old), str(old+50))), (packet, packet+"\n"+packet),
                (packet, packet.replace("Look 1 ", "Look 4 ")), ("MAGS_FLY w true 1 false", ""),
                ("MAGS_CAMERA stream=0 connected", "MAGS_CAMERA stream=1 connected"),
                ("MAGS_PIXELS 0 22", "MAGS_PIXELS 1 22"), ("MAGS_RX scene 22", "MAGS_RX scene 21"),
                ("MAGS_FRAME 16 13", "MAGS_FRAME 16 21"),
                ("MAGS_FLY_GUARD_DONE", "MAGS_RECEIPT edit\nMAGS_FLY_GUARD_DONE"),
                ("MAGS_FLY_GUARD_DONE", "MAGS_FLY_GUARD_DONE\nMAGS_MOTION Look 0 999999")):
            self.assertIn(old_text, text)
            with self.subTest(change=new_text), self.assertRaises(RuntimeError):
                proof.correlate(text.replace(old_text, new_text, 1), rows(history))
        with self.assertRaisesRegex(RuntimeError, "painted"):
            proof.correlate("\n".join(line for line in text.splitlines() if not line.startswith("MAGS_FRAME ")), rows(history))

    def test_no_skipped_capture_between_two_apparently_adjacent_poses(self):
        text, history = simulated()

        def add_drop(first):
            return "\n".join(line[:-1]+"1" if (line.startswith("MAGS_RX scene ") and
                                                int(line.split()[2]) >= first) else line
                             for line in text.splitlines())

        # The first transition spans 13 -> 14. A prior or later drop is harmless.
        for first in (13, 15):
            self.assertEqual(proof.correlate(add_drop(first), rows(history))["simultaneous"], 9)
        with self.assertRaisesRegex(RuntimeError, "Drop across"):
            proof.correlate(add_drop(14), rows(history))

    def test_closed_hash_checked_fixture_and_changed_history(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()/"Lab"
            for name, content in {
                ".mags-disposable":b"", check.VIEW:b"fixture", check.ALIGNMENT:b"alignment",
                "Assets/Editor/PierLab.cs":b"test", check.NORTH:b"scene", check.NORTH+".meta":b"metadata",
                "ProjectSettings/ProjectVersion.txt":b"m_EditorVersion: 6000.5.10f1\n",
            }.items():
                path = root/name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(content)
            ticket = check.prepare(root, history=True)
            work = root/check.RECORD
            lease = check.read(work, "lease.json")
            (work/"issued").write_text(ticket)
            start = time.time_ns()//1_000_000
            text, history = simulated(start=start)
            log = root.parent/"input.log"
            log.write_text(text)
            first = dict(ticket=ticket, pid=124, startedUtcMs=start, sceneHash=lease["sceneHash"],
                         initialDirty=False, reason="ready")
            (work/"ready.json").write_text(json.dumps(first))
            for name, receipt in (("samples.jsonl", "closed.json"), ("history.jsonl", "history-closed.json")):
                data = work/name
                data.write_bytes(b"".join(rows(history)))
                record = dict(first, dirtySeen=False, finalDirty=False, sessions=1, ticks=len(history),
                              count=len(history), endedUtcMs=start+10000, samplesHash=check.digest(data),
                              history=lease["history"], alignment=lease["alignment"],
                              reason="closed" if name == "history.jsonl" else "stop")
                (work/receipt).write_text(json.dumps(record))
            self.assertTrue(proof.run(root, 124, log)["sceneUnchanged"])
            with self.assertRaises(RuntimeError):
                proof.run(root, 125, log)
            (work/"history.jsonl").write_bytes(b"{}\n")
            with self.assertRaises(RuntimeError):
                proof.run(root, 124, log)


if __name__ == "__main__":
    unittest.main()
