"""Synthetic correlations for the exact in-window 11-stage GPUI replay."""
import io
import json
import math
import unittest

import flight


def exercise(fault=None, long=False):
    lines, rows = (["MAGS_FLIGHT_DURATION 4"] if long else []), []
    start = 1_800_000_000_000
    tick, angle, x, z, ack = 0, 0., 0., 0., 0
    for stage, mask, ms in flight.STAGES:
        if long and (stage not in flight.RELEASE or fault == "extended-release"):
            ms *= 4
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
                if stage == "diagonal" and fault == "middle-gap" and 2500 <= offset <= 3500:
                    turning = False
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
    def test_duration_marker_scales_only_seven_motion_phases_and_preserves_coverage(self):
        text, stream = exercise(long=True)
        result = flight.correlate(text, stream, history=True)
        self.assertEqual(result["durationMultiplier"], 4)
        self.assertEqual(result["activeHoldMs"], 36000)
        self.assertEqual([s["heldMs"] for s in result["stages"][-4:]], [900, 600, 650, 650])
        for row in result["stages"][:7]:
            self.assertEqual(len(row["coverageBins"]), 12)
            self.assertGreaterEqual(min(row["coverageBins"]), 2)
        with self.assertRaises(RuntimeError):
            flight.parse(exercise("extended-release", long=True)[0])
        with self.assertRaises(RuntimeError):
            flight.correlate(*exercise("middle-gap", long=True))

    def test_missing_false_repeated_late_and_noncanonical_duration_markers_are_rejected(self):
        text, _ = exercise(long=True)
        marker = "MAGS_FLIGHT_DURATION 4"
        short, _ = exercise()
        body = text.split("\n", 1)[1]
        first, rest = body.split("\n", 1)
        for bad in (body, marker+"\n"+short, marker+"\n"+text, first+"\n"+marker+"\n"+rest,
                    text+"\n"+marker, text.replace(marker, marker+" extra"), text.replace(marker, " "+marker),
                    text.replace(marker, "MAGS_FLIGHT_DURATION 1"), text.replace(marker, marker[:-1]+"04")):
            with self.assertRaises(RuntimeError):
                flight.parse(bad)

    def test_all_keys_and_release_phases_are_measured_in_the_camera_frame(self):
        summary = flight.correlate(*exercise())
        self.assertEqual((summary["durationMultiplier"], summary["activeHoldMs"]), (1, 9000))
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
