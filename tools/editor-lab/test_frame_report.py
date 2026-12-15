import json
import unittest
from frame_report import summarize, flow_errors


class FrameReportTest(unittest.TestCase):
    def test_surfaces_and_sequence_reuse(self):
        data = summarize([
            "MAGS_RX scene 1 100 107 350 0", "MAGS_FRAME 1 20 120",
            "MAGS_FRAME 1 40 140", "MAGS_RX game 2 120 130 30 2",
            "MAGS_GAME_FRAME 2 16 136", "MAGS_RX scene 1 201 209 300 0",
            "MAGS_FRAME 1 18 219", "MAGS_RX scene 2 301 309 100 0"])
        self.assertEqual(data["scene"]["arrivals"], 3)
        self.assertEqual(data["scene"]["paints"], 2)
        self.assertEqual(data["scene"]["matched"], 2)
        self.assertEqual(data["scene"]["capture_to_arrival_p95_ms"], 8)
        self.assertEqual(data["scene"]["arrival_to_paint_p95_ms"], 13)
        self.assertEqual(data["scene"]["max_paint_gap_ms"], 99)
        self.assertEqual(data["game"]["max_reported_drops"], 2)
        self.assertEqual(data["game"]["capture_to_paint_p95_ms"], 16)

    def test_invalid_or_missing_times_are_not_zero_latency(self):
        data = summarize(["MAGS_RX game 1 123 120 30 2", "MAGS_FRAME 3 12 99",
                          "MAGS_GAME_FRAME 1", "MAGS_FRAME 1 -4 120"])
        self.assertEqual(data["invalid_timestamps_or_rows"], 3)
        self.assertNotIn("game", data)
        self.assertIsNone(data["scene"]["arrival_to_paint_p95_ms"])

    def test_transitions_and_idle_intervals(self):
        rows = [json.dumps(dict(elapsed_s=i*5, frames=n, visibility=dict(
            desktop=dict(front=True, onscreen=visible)))) for i, (n, visible) in
            enumerate([(20, True), (5, True), (0, False), (0, False)], 1)]
        groups = summarize([], ['{"command":"ping"}'] + rows)["sampled_intervals"]
        self.assertEqual(groups["front"]["fps"], 1)
        self.assertEqual(groups["offscreen"]["zero_intervals"], 1)
        self.assertEqual(groups["transition"]["seconds"], 10)

    def test_a_live_heartbeat_cannot_hide_a_dead_socket(self):
        trace = ["MAGS_RX scene 1 100 105 1 0", "MAGS_FRAME 1 7 107",
                 "MAGS_RX scene 2 120 125 1 0", "MAGS_FRAME 2 7 127",
                 "MAGS_FRAME 2 20000 20120"]
        rows = [json.dumps(dict(total_s=20, trailing_gap_ms=19993))]
        self.assertEqual(flow_errors(summarize(trace, rows)), ["stream ended early"])
        trace.append("MAGS_RX scene 3 20090 20100 1 0")
        self.assertEqual(flow_errors(summarize(trace, rows)), ["binary stream interrupted"])

    def test_visible_freeze_fails_while_unpainted_background_is_distinct(self):
        rx = [f"MAGS_RX scene {i} {i*1000} {i*1000+5} 2 0" for i in range(1, 23)]
        trace = rx + ["MAGS_FRAME 1 8 1008", "MAGS_FRAME 2 8 2008"]
        def result(front):
            rows = [json.dumps(dict(elapsed_s=i, frames=0, ms_since_paint=20000,
                         visibility=dict(desktop=dict(front=front, onscreen=True)))) for i in (10, 22)]
            rows.append(json.dumps(dict(total_s=22, trailing_gap_ms=20000)))
            return flow_errors(summarize(trace, rows))
        self.assertEqual(result(True), ["stale foreground paint"])
        self.assertEqual(result(False), [])
