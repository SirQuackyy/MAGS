"""Synthetic correlations for the exact in-window 11-stage GPUI replay."""
import io
import json
import math
import unittest

import flight


def exercise(fault=None):
    lines, rows = [], []
    start = 1_800_000_000_000
    tick, angle, x, z, ack = 0, 0., 0., 0., 0
    for stage, mask, ms in flight.STAGES:
        lines.append(f"MAGS_FLIGHT_BEGIN {stage} {start} {mask}")
        active = stage not in flight.RELEASE
        for offset in range(25, ms + 1, 25):
            tick += 1
            at = start + offset
            update = active or (fault == "release" and stage == "right-up" and offset == 350)
            if update:
                ack = at-12
                lines.append(f"MAGS_MOTION Look 4 {ack}")
                turning = not (stage == "diagonal" and fault == "stalled" and offset > 800)
                if turning:
                    angle += .01
                dx = bool(mask & 8) - bool(mask & 2)
                dz = bool(mask & 1) - bool(mask & 4)
                if stage == "strafe" and fault == "wrong-sign":
                    dx *= -1
                if stage == "opposed" and fault == "opposed":
                    dz = 1
                if stage == "forward" and fault == "alternating":
                    angle -= .01 if tick % 2 else 0
                    dz = int(tick % 2)
                x += .08*(dx*math.cos(angle)+dz*math.sin(angle))
                z += .08*(dz*math.cos(angle)-dx*math.sin(angle))
            session = 2 if fault == "reconnect" and tick > 65 else 1
            rows.append(dict(tick=tick, session=session, utcMs=at, elapsedMs=tick*25, seq=tick, ack=ack,
                             p=[x, 1, z], q=[0,math.sin(angle/2),0,math.cos(angle/2)],
                             orthographic=False, dirty=False))
            if offset % 100 == 0:
                axes = mask if active else 0
                lines.append(f"MAGS_PIXELS 4 {tick} {ack} {tick+100}")
                lines.append(f"MAGS_RX scene {tick} {at} {at+3} 300 0")
                lines.append(f"MAGS_FLIGHT_FRAME {stage} {at} {tick} {at} {ack} {axes}")
        start += ms
        lines.append(f"MAGS_FLIGHT_END {stage} {start}")
    lines.append("MAGS_FLIGHT_DONE")
    return "\n".join(lines), io.BytesIO(b"".join((json.dumps(row)+"\n").encode() for row in rows))


class Correlation(unittest.TestCase):
    def test_all_keys_and_release_phases_are_measured_in_the_camera_frame(self):
        summary = flight.correlate(*exercise())
        stages = {s["name"]: s for s in summary["stages"]}
        self.assertEqual(len(stages), 11)
        self.assertGreater(stages["forward"]["forward"], 0)
        self.assertAlmostEqual(stages["diagonal"]["forward"], stages["diagonal"]["right"])
        self.assertLess(stages["back"]["forward"], 0)
        self.assertLess(stages["left"]["right"], 0)
        self.assertGreater(stages["opposed"]["turned"], 10)
        for name in {"opposed", *flight.RELEASE}:
            self.assertEqual(stages[name]["moved"], 0)

    def test_every_observed_gpui_frame_matches_exact_camera_sequence_timestamp_ack_and_pixels(self):
        text, stream = exercise()
        result = flight.correlate(text, stream, history=True)
        self.assertEqual(result["joinedFrames"], text.count("MAGS_FLIGHT_FRAME "))
        for before, after in (("MAGS_RX scene 4 ", "MAGS_RX scene 3 "),
                              ("MAGS_PIXELS 4 4 ", "MAGS_PIXELS 4 3 "),
                              ("MAGS_PIXELS 4 4 1800000000088", "MAGS_PIXELS 4 4 1800000000087")):
            changed = text.replace(before, after, 1)
            self.assertNotEqual(text, changed)
            with self.assertRaises(RuntimeError):
                flight.correlate(changed, io.BytesIO(stream.getvalue()), history=True)

    def test_sparse_trace_stays_diagnostic_only(self):
        text, stream = exercise()
        rows = [json.loads(line) for line in stream.getvalue().splitlines()[::8]]
        for i, row in enumerate(rows):
            row["tick"] = i+1
        raw = b"".join((json.dumps(row)+"\n").encode() for row in rows)
        with self.assertRaises(RuntimeError):
            flight.correlate(text, io.BytesIO(raw))
        advisory = flight.correlate(text, io.BytesIO(raw), diagnostic=True)
        self.assertIn("diagnostic only", advisory["scope"])
        self.assertNotIn("simultaneousUpdates", advisory)

    def test_wrong_heading_sequential_motion_or_late_motion_cannot_substitute_for_overlap(self):
        for fault in ("stalled", "release", "wrong-sign", "opposed", "alternating", "reconnect"):
            with self.subTest(fault=fault), self.assertRaises(RuntimeError):
                flight.correlate(*exercise(fault))

    def test_invalid_input_ownership_unexpected_mutations_and_incomplete_receipts_are_rejected(self):
        text, _ = exercise()
        for bad in (text.replace("MAGS_FLIGHT_DONE", ""), text+"\nMAGS_FLIGHT_DONE",
                    text.replace("forward 1800000000000 1", "forward 1800000000000 9"),
                    text.replace("MAGS_FLIGHT_BEGIN back", "MAGS_FLIGHT_BEGIN left"),
                    text.replace("MAGS_MOTION Look", "MAGS_MOTION Pan", 1),
                    text+"\nMAGS_RECEIPT edit", text+"\nMAGS_FLIGHT_ABORT test"):
            with self.assertRaises(RuntimeError):
                flight.parse(bad)


if __name__ == "__main__":
    unittest.main()
