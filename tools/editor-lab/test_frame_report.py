import json
import unittest
from frame_report import summarize, flow_errors, target_errors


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

    def test_target_rejects_duplicates_gaps_missing_visibility_and_mixed_game(self):
        trace = []
        for i in range(900):
            t = i * 33
            trace.extend([f"MAGS_RX scene {i} {t} {t+2} 20 0",
                          f"MAGS_FRAME {i} 4 {t+4}", f"MAGS_FRAME {i} 5 {t+5}"])
        def run(frames=(300, 300, 300), observed=True):
            vis = dict(display_asleep=False, desktop=dict(front=True, onscreen=True, hidden=False),
                       editor=dict(front=False))
            rows = [json.dumps(dict(elapsed_s=i*10, frames=n, visibility=vis if observed else {}))
                    for i,n in enumerate(frames,1)]
            rows.append(json.dumps(dict(total_s=30, frames=sum(frames), trailing_gap_ms=6)))
            return target_errors(summarize(trace, rows))
        self.assertEqual(run(), [])
        trace.append("MAGS_RESOLUTION 0 960 540")
        self.assertIn("requires 1280x720 throughout", run())
        trace.append("MAGS_RESOLUTION 1 1280 720")
        self.assertIn("requires 1280x720 throughout", run())
        trace.pop(-2)
        self.assertEqual(run(), [])
        trace.pop()
        self.assertTrue(run(observed=False))
        self.assertTrue(run((301, 299, 300)))
        trace.pop()
        trace.pop()
        self.assertTrue(run())
        trace.append("MAGS_FRAME 899 4 29671")
        trace.append("MAGS_RX game 900 29900 29902 2 0")
        self.assertTrue(run())
